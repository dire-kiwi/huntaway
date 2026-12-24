//! Sessions one host asserts to another: who a call is for, signed with the token of the host that is asked.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::contract::types::{AssertedSession, AssertedSessionKind, Scope};
use crate::platform::json;
use crate::platform::time;
use crate::rpc::Session;
use crate::rpc::session::{BOARD, DEVICE, Kind};

pub const LINK_HEADER: &str = "x-huntaway-link";
pub const SESSION_HEADER: &str = "x-huntaway-session";

fn mac(token: &str, payload: &str) -> Hmac<Sha256> {
    Hmac::<Sha256>::new_from_slice(token.as_bytes()).expect("a key of any length").chain_update(payload)
}

/// Seals a session for the host with this token.
pub fn seal(token: &str, session: &AssertedSession) -> String {
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(session).unwrap_or_default());
    let tag = URL_SAFE_NO_PAD.encode(mac(token, &payload).finalize().into_bytes());
    format!("{payload}.{tag}")
}

/// What a kind of session may do at most, whatever it says it may.
pub fn allowed(kind: AssertedSessionKind, scope: &str) -> bool {
    match kind {
        AssertedSessionKind::Link => scope == "link" || BOARD.contains(&scope),
        AssertedSessionKind::Device => DEVICE.contains(&scope),
        AssertedSessionKind::Board => BOARD.contains(&scope),
    }
}

/// The session that a link sealed with this host's token, unless it is over.
pub fn open(token: &str, link: &str, sealed: &str) -> Option<Session> {
    let word = |s: &str, max: usize| (1..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    let (payload, tag) = sealed.split_once('.').filter(|(p, t)| word(p, 4096) && word(t, 43))?;
    if !word(link, 200) {
        return None;
    }
    mac(token, payload).verify_slice(&URL_SAFE_NO_PAD.decode(tag).ok()?).ok()?;
    let said: AssertedSession = json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
    (said.exp > time::now_ms()).then(|| session_of(&said, link))
}

pub fn session_of(said: &AssertedSession, link: &str) -> Session {
    let kind = match said.kind {
        AssertedSessionKind::Board => Kind::Board,
        AssertedSessionKind::Device => Kind::Device,
        AssertedSessionKind::Link => Kind::Link,
    };
    Session {
        kind,
        scopes: said.scopes.iter().map(|s| s.as_str()).filter(|s| allowed(said.kind, s)).map(str::to_owned).collect(),
        device_id: said.device_id.clone().filter(|_| kind == Kind::Device),
        via_link: Some(link.to_owned()),
    }
}

/// What a host itself asks another with.
pub fn link_session() -> AssertedSession {
    let scopes = BOARD.iter().chain(&["link"]).filter_map(|s| Scope::read(s)).collect();
    AssertedSession { kind: AssertedSessionKind::Link, scopes, device_id: None, exp: time::now_ms() + super::LINKED_MS }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(kind: AssertedSessionKind, device: Option<&str>) -> AssertedSession {
        let scopes = ["read", "operate", "admin", "link"].iter().filter_map(|s| Scope::read(s)).collect();
        AssertedSession { kind, scopes, device_id: device.map(str::to_owned), exp: time::now_ms() + 60_000 }
    }

    #[test]
    fn a_session_is_opened_by_the_host_it_is_for() {
        let device = said(AssertedSessionKind::Device, Some("d"));
        let sealed = seal("token", &device);
        let open_it = open("token", "hub", &sealed).unwrap();
        assert_eq!((open_it.kind, open_it.scopes, open_it.device_id.as_deref()), (Kind::Device, vec!["read".into(), "operate".into()], Some("d")));
        assert_eq!(open_it.via_link.as_deref(), Some("hub"));
        assert!(open("other", "hub", &sealed).is_none() && open("token", "a b", &sealed).is_none() && open("token", "", &sealed).is_none());
        let (payload, tag) = sealed.split_once('.').unwrap();
        let more = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&said(AssertedSessionKind::Board, None)).unwrap());
        assert!(open("token", "hub", &format!("{more}.{tag}")).is_none() && open("token", "hub", payload).is_none());
        assert!(open("token", "hub", &seal("token", &AssertedSession { exp: time::now_ms(), ..device })).is_none());
    }

    #[test]
    fn only_a_link_may_link() {
        let scopes = |kind| open("t", "h", &seal("t", &said(kind, Some("d")))).unwrap();
        assert!(!scopes(AssertedSessionKind::Board).may("link") && scopes(AssertedSessionKind::Board).device_id.is_none());
        assert!(scopes(AssertedSessionKind::Link).may("link"));
    }
}
