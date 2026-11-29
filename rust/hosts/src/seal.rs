//! The session a hub asserts for a socket it relays (apps/server/src/hosts/SessionSeal.ts; docs/plan/08-hosts.md,
//! Relay): `<payload>.<mac>` in the upgrade request's `x-huntaway-session`, the hub's id in `x-huntaway-link`. The
//! payload is the session's JSON (`AssertedSession`, in the schema's order) as base64url, and the mac
//! HMAC-SHA256(the board token of the host that serves the socket, the payload's text) as base64url, both unpadded,
//! byte for byte the TypeScript's: a TypeScript hub's seal opens here, and this host's seal opens on a TypeScript host.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use huntaway_protocol::contracts::{AssertedSession, AssertedSessionKind, Scope as WireScope};
use huntaway_protocol::session::{BOARD_SCOPES, Scope, Session, SessionKind};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// The longest payload taken (`SEALED`'s `{1,4096}`), and the length of a 32-byte mac as unpadded base64url.
const MAX_PAYLOAD: usize = 4096;
const MAC_LEN: usize = 43;

fn base64url_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

/// A link's id as the header gives it (`LINK`: a host id). A value joined with a second header of the name (`a, b`)
/// fails.
fn well_formed_link(link: &str) -> bool {
    !link.is_empty() && link.len() <= 200 && link.bytes().all(base64url_char)
}

/// The protocol's scope for the contract's.
pub fn scope_of(scope: WireScope) -> Scope {
    match scope {
        WireScope::Read => Scope::Read,
        WireScope::Operate => Scope::Operate,
        WireScope::Git => Scope::Git,
        WireScope::Terminal => Scope::Terminal,
        WireScope::Settings => Scope::Settings,
        WireScope::Admin => Scope::Admin,
        WireScope::Link => Scope::Link,
    }
}

/// The contract's scope for the protocol's.
pub fn wire_scope(scope: Scope) -> WireScope {
    match scope {
        Scope::Read => WireScope::Read,
        Scope::Operate => WireScope::Operate,
        Scope::Git => WireScope::Git,
        Scope::Terminal => WireScope::Terminal,
        Scope::Settings => WireScope::Settings,
        Scope::Admin => WireScope::Admin,
        Scope::Link => WireScope::Link,
    }
}

pub fn kind_of(kind: AssertedSessionKind) -> SessionKind {
    match kind {
        AssertedSessionKind::Board => SessionKind::Board,
        AssertedSessionKind::Device => SessionKind::Device,
        AssertedSessionKind::Link => SessionKind::Link,
    }
}

pub fn wire_kind(kind: SessionKind) -> AssertedSessionKind {
    match kind {
        SessionKind::Board => AssertedSessionKind::Board,
        SessionKind::Device => AssertedSessionKind::Device,
        SessionKind::Link => AssertedSessionKind::Link,
    }
}

/// Whether a session of `kind` may have `scope`: one of kind `link` (a hub's own connection) `link` too, a relayed
/// client never; a device only `read` and `operate`.
fn allowed(kind: AssertedSessionKind, scope: Scope) -> bool {
    match kind {
        AssertedSessionKind::Link => true,
        AssertedSessionKind::Device => matches!(scope, Scope::Read | Scope::Operate),
        AssertedSessionKind::Board => BOARD_SCOPES.contains(&scope),
    }
}

/// The session a host gives a sealed assertion it has checked (`sessionOf`): no scope beyond what its kind may have,
/// each once, in the order asserted.
pub fn session_of(asserted: &AssertedSession, via: &str) -> Session {
    let mut scopes: Vec<Scope> = Vec::new();
    for s in asserted.scopes.iter().map(|s| scope_of(*s)) {
        if allowed(asserted.kind, s) && !scopes.contains(&s) {
            scopes.push(s);
        }
    }
    Session {
        kind: kind_of(asserted.kind),
        scopes,
        device_id: if asserted.kind == AssertedSessionKind::Device {
            asserted.device_id.clone()
        } else {
            None
        },
        via_link: Some(via.to_owned()),
    }
}

fn mac_of(key: &str, payload: &str) -> HmacSha256 {
    let mut mac =
        HmacSha256::new_from_slice(key.as_bytes()).expect("HMAC takes a key of any length");
    mac.update(payload.as_bytes());
    mac
}

/// `<payload>.<mac>` for `session`, under `key` (the board token of the host that will serve the socket).
pub fn seal(key: &str, session: &AssertedSession) -> String {
    let json = serde_json::to_string(session).expect("a session always encodes");
    let payload = URL_SAFE_NO_PAD.encode(json.as_bytes());
    let tag = mac_of(key, &payload).finalize().into_bytes();
    format!("{payload}.{}", URL_SAFE_NO_PAD.encode(tag))
}

/// The session a socket's upgrade headers assert, if `link` is a well-formed id and `sealed` is well formed, sealed
/// under `own` (this host's board token) and not expired at `now_ms`. Anything else is none: the caller refuses.
pub fn open(own: &str, link: &str, sealed: &str, now_ms: i64) -> Option<Session> {
    if !well_formed_link(link) {
        return None;
    }
    let (payload, tag) = sealed.split_once('.')?;
    if payload.is_empty()
        || payload.len() > MAX_PAYLOAD
        || !payload.bytes().all(base64url_char)
        || tag.len() != MAC_LEN
        || !tag.bytes().all(base64url_char)
    {
        return None;
    }
    let tag = URL_SAFE_NO_PAD.decode(tag).ok()?;
    mac_of(own, payload).verify_slice(&tag).ok()?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let asserted: AssertedSession = serde_json::from_slice(&bytes).ok()?;
    if asserted.exp <= now_ms {
        return None;
    }
    Some(session_of(&asserted, link))
}

/// Milliseconds since the epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asserted(kind: AssertedSessionKind, scopes: &[WireScope], exp: i64) -> AssertedSession {
        AssertedSession {
            kind,
            scopes: scopes.to_vec(),
            device_id: (kind == AssertedSessionKind::Device).then(|| "dev-1".to_owned()),
            exp,
        }
    }

    #[test]
    fn seals_as_the_typescript_does() {
        // What the TS server writes for it: the schema's JSON as base64url, its HMAC-SHA256 under the token (node:crypto).
        let s = asserted(
            AssertedSessionKind::Board,
            &[WireScope::Read, WireScope::Operate],
            1_900_000_000_000,
        );
        assert_eq!(
            seal("secret-token", &s),
            "eyJraW5kIjoiYm9hcmQiLCJzY29wZXMiOlsicmVhZCIsIm9wZXJhdGUiXSwiZGV2aWNlX2lkIjpudWxsLCJleHAiOjE5MDAwMDAwMDAwMDB9.rOmL1dSIx0u05DqIsu5pokT2HosgfU5m_EFaoO8F238"
        );
    }

    #[test]
    fn opens_only_its_own_well_formed_unexpired_seal() {
        let s = asserted(
            AssertedSessionKind::Board,
            &[WireScope::Read, WireScope::Admin],
            2_000,
        );
        let sealed = seal("own", &s);
        let got = open("own", "hub-1", &sealed, 1_000).expect("opens");
        assert_eq!(got.kind, SessionKind::Board);
        assert_eq!(got.scopes, vec![Scope::Read, Scope::Admin]);
        assert_eq!(got.via_link.as_deref(), Some("hub-1"));
        // Another key, expired, a spoiled link or a header joined with another of its name: refused.
        assert!(open("other", "hub-1", &sealed, 1_000).is_none());
        assert!(open("own", "hub-1", &sealed, 2_000).is_none());
        assert!(open("own", "hub-1, hub-2", &sealed, 1_000).is_none());
        assert!(open("own", "hub-1", &format!("{sealed}, {sealed}"), 1_000).is_none());
        assert!(open("own", "", &sealed, 1_000).is_none());
    }

    #[test]
    fn a_relayed_client_never_gets_link_and_a_device_only_read_and_operate() {
        let all = [
            WireScope::Read,
            WireScope::Operate,
            WireScope::Git,
            WireScope::Admin,
            WireScope::Link,
            WireScope::Read,
        ];
        let board = session_of(&asserted(AssertedSessionKind::Board, &all, 1), "h");
        assert_eq!(
            board.scopes,
            vec![Scope::Read, Scope::Operate, Scope::Git, Scope::Admin]
        );
        let device = session_of(&asserted(AssertedSessionKind::Device, &all, 1), "h");
        assert_eq!(device.scopes, vec![Scope::Read, Scope::Operate]);
        assert_eq!(device.device_id.as_deref(), Some("dev-1"));
        let link = session_of(&asserted(AssertedSessionKind::Link, &all, 1), "h");
        assert!(link.has(Scope::Link));
    }
}
