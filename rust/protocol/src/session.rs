//! Sessions and scopes (packages/contracts/src/session.ts; docs/plan/05-protocol.md, Sessions and scopes).

use serde::{Deserialize, Serialize};

/// What a session may do. Every method but `public.*` names the one it needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Read,
    Operate,
    Git,
    Terminal,
    Settings,
    Admin,
    Link,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Read => "read",
            Scope::Operate => "operate",
            Scope::Git => "git",
            Scope::Terminal => "terminal",
            Scope::Settings => "settings",
            Scope::Admin => "admin",
            Scope::Link => "link",
        }
    }
}

/// Every scope the board token gives: all but `link`.
pub const BOARD_SCOPES: &[Scope] = &[
    Scope::Read,
    Scope::Operate,
    Scope::Git,
    Scope::Terminal,
    Scope::Settings,
    Scope::Admin,
];

/// Who is calling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionKind {
    Board,
    Device,
    Link,
}

/// Who was let in, and what it may do (`SessionShape`): its kind, its scopes (in the order they were given), the paired
/// device it is, and the link a hub relayed it over (a sealed session, `x-huntaway-session`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub kind: SessionKind,
    pub scopes: Vec<Scope>,
    pub device_id: Option<String>,
    /// Set when a hub relays for someone: the hub's host id (`x-huntaway-link`).
    pub via_link: Option<String>,
}

impl Session {
    /// The board token's.
    pub fn board() -> Session {
        Session {
            kind: SessionKind::Board,
            scopes: BOARD_SCOPES.to_vec(),
            device_id: None,
            via_link: None,
        }
    }

    /// The hub token's: a host that dialled in, `link` alone.
    pub fn hub() -> Session {
        Session {
            kind: SessionKind::Link,
            scopes: vec![Scope::Link],
            device_id: None,
            via_link: None,
        }
    }

    pub fn has(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope)
    }
}

/// The token of an `authorization: Bearer <token>` header (apps/server/src/rpc/AuthLive.ts `bearer`): the scheme in
/// any case, one token, spaces around it allowed.
pub fn bearer(authorization: Option<&str>) -> Option<&str> {
    let value = authorization?;
    let rest = value
        .get(..6)
        .filter(|s| s.eq_ignore_ascii_case("bearer"))
        .map(|_| &value[6..])?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let token = rest.trim();
    if token.is_empty() || token.contains(char::is_whitespace) {
        None
    } else {
        Some(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_bearer_token_as_the_ts_server_does() {
        assert_eq!(bearer(Some("Bearer abc")), Some("abc"));
        assert_eq!(bearer(Some("bearer   abc  ")), Some("abc"));
        assert_eq!(bearer(Some("Bearer a, Bearer b")), None);
        assert_eq!(bearer(Some("Bearerabc")), None);
        assert_eq!(bearer(Some("Basic abc")), None);
        assert_eq!(bearer(Some("Bearer ")), None);
        assert_eq!(bearer(None), None);
    }
}
