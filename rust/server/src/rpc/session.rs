//! Who calls: the board's owner with its token, a paired device with its own, or a linked host.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use crate::app::App;
use crate::error::{Error, Res};
use crate::hosts::seal::{self, LINK_HEADER, SESSION_HEADER};
use crate::platform::text::same_secret;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Board,
    Device,
    Link,
    Nobody,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub kind: Kind,
    pub scopes: Vec<String>,
    pub device_id: Option<String>,
    /// The link it came by, for a call another host passes on.
    pub via_link: Option<String>,
}

pub const BOARD: &[&str] = &["read", "operate", "git", "terminal", "settings", "admin"];
pub const DEVICE: &[&str] = &["read", "operate"];

impl Session {
    pub fn new(kind: Kind, scopes: &[&str]) -> Self {
        Self { kind, scopes: scopes.iter().map(|s| (*s).to_owned()).collect(), device_id: None, via_link: None }
    }
    pub fn board() -> Self {
        Self::new(Kind::Board, BOARD)
    }
    pub fn nobody() -> Self {
        Self::new(Kind::Nobody, &[])
    }
    pub fn may(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }
    /// Who this is, for what it changes.
    pub fn actor(&self) -> crate::platform::changes::Actor {
        use crate::platform::changes::Actor;
        self.device_id.clone().filter(|_| self.kind == Kind::Device).map_or(Actor::User, Actor::Device)
    }
}

/// A call's headers, their names in lowercase.
#[derive(Clone, Debug, Default)]
pub struct Headers {
    given: BTreeMap<String, String>,
    /// Which connection it came over, for what holds only on that one.
    pub connection: u64,
}

impl Headers {
    pub fn of_http(headers: &axum::http::HeaderMap) -> Self {
        static CONNECTION: AtomicU64 = AtomicU64::new(1);
        let given = headers.iter().filter_map(|(k, v)| Some((k.as_str().to_ascii_lowercase(), v.to_str().ok()?.to_owned()))).collect();
        Self { given, connection: CONNECTION.fetch_add(1, Ordering::Relaxed) }
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        self.given.get(name).map(String::as_str)
    }
    pub fn set(&mut self, name: &str, value: &str) {
        self.given.insert(name.to_ascii_lowercase(), value.to_owned());
    }
    pub fn remove(&mut self, name: &str) {
        self.given.remove(name);
    }
    /// Adds a request's own, which are a list of pairs.
    pub fn add(&mut self, pairs: &Value) {
        for pair in pairs.as_array().into_iter().flatten() {
            if let (Some(name), Some(value)) = (pair[0].as_str(), pair[1].as_str()) {
                self.set(name, value);
            }
        }
    }
    pub fn bearer(&self) -> Option<&str> {
        let (kind, token) = self.get("authorization")?.trim().split_once(char::is_whitespace)?;
        let token = token.trim();
        (kind.eq_ignore_ascii_case("bearer") && !token.is_empty() && !token.contains(char::is_whitespace)).then_some(token)
    }
}

pub fn of(app: &App, headers: &Headers) -> Res<Session> {
    let (link, sealed) = (headers.get(LINK_HEADER), headers.get(SESSION_HEADER));
    if link.is_some() || sealed.is_some() {
        return seal::open(&app.identity.token, link.unwrap_or_default(), sealed.unwrap_or_default()).ok_or(Error::Unauthorized);
    }
    let given = headers.bearer().ok_or(Error::Unauthorized)?;
    if same_secret(given, &app.identity.token) {
        return Ok(Session::board());
    }
    if same_secret(given, &app.identity.hub_token) {
        return Ok(Session::new(Kind::Link, &["link"]));
    }
    let device = crate::hosts::devices::by_token(app, given)?.ok_or(Error::Unauthorized)?;
    Ok(Session { device_id: Some(device), ..Session::new(Kind::Device, DEVICE) })
}
