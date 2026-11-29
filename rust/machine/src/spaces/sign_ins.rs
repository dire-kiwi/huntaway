//! Sign-ins for Spaces (apps/server/src/spaces/SignIns.ts, HE-48; docs/plan/06-server.md, Spaces), after Cua's
//! Keyvault: a profile's saved logins, which the host's server types into a running Space's browser when the user
//! allows it ([`SignIns::sign_in`], from the host's page or the `space_sign_in` tool, which asks the user first). Kept
//! in `sign_ins` (`huntaway_store::rows::sign_in`); the password goes from the RPC's payload to the driver's
//! `browser_type`, and no answer has it.

use std::sync::Arc;

use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{NewSignIn, SignIn, SignInChange, SignedIn};
use huntaway_protocol::errors::RpcError;
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::profile;
use huntaway_store::rows::sign_in::{self, NewSignInRow, SignInRow, SignInSet};
use serde_json::{Value, json};

use super::containers::js_trim;
use super::fill::{DriverCall, Fill, fill_sign_in, origin_of};
use super::service::Spaces;

/// Where the tab to fill is: the caller's own, from its `get_browser_state` (both ids or neither).
#[derive(Debug, Clone, Default)]
pub struct SignInTab {
    pub session: Option<String>,
    pub target_id: Option<String>,
    pub tab_id: Option<String>,
}

fn wire(r: SignInRow) -> SignIn {
    SignIn {
        id: r.id,
        profile_id: r.profile_id,
        origin: r.origin,
        login_url: r.login_url,
        username: r.username,
        label: r.label,
        created_at: r.created_at,
        updated_at: r.updated_at,
        last_used_at: r.last_used_at,
    }
}

/// Trimmed, or None when blank.
fn trimmed(s: Option<&str>) -> Option<String> {
    let t = js_trim(s.unwrap_or(""));
    (!t.is_empty()).then(|| t.to_owned())
}

/// The site's origin, or why the address isn't one.
fn site(url: &str) -> Result<String, RpcError> {
    origin_of(url).ok_or_else(|| RpcError::Invalid {
        field: "url".into(),
        reason: "Give the site's http:// or https:// address.".into(),
    })
}

/// `new URL(url.trim()).href`.
fn href(url: &str) -> String {
    url::Url::parse(js_trim(url)).map_or_else(|_| url.to_owned(), |u| u.to_string())
}

fn not_found(id: &str) -> RpcError {
    RpcError::NotFound {
        what: "sign-in".into(),
        id: id.to_owned(),
    }
}

fn defect(e: huntaway_store::Error) -> RpcError {
    RpcError::Unavailable {
        what: "spaces".into(),
        reason: e.to_string(),
    }
}

pub struct SignIns {
    db: Arc<Db>,
    spaces: Arc<Spaces>,
}

impl SignIns {
    pub fn new(db: Arc<Db>, spaces: Arc<Spaces>) -> SignIns {
        SignIns { db, spaces }
    }

    fn found(&self, id: &str) -> Result<SignIn, RpcError> {
        self.db
            .read(|c| sign_in::get(c, id))
            .map_err(defect)?
            .map(wire)
            .ok_or_else(|| not_found(id))
    }

    /// A profile's sign-ins (every profile's when left out).
    pub fn list(&self, profile: Option<&str>) -> Result<Vec<SignIn>, RpcError> {
        Ok(self
            .db
            .read(|c| sign_in::list(c, profile))
            .map_err(defect)?
            .into_iter()
            .map(wire)
            .collect())
    }

    pub fn create(&self, input: NewSignIn) -> Result<SignIn, RpcError> {
        let there = self
            .db
            .read(|c| profile::get(c, &input.profile_id))
            .map_err(defect)?;
        if there.is_none() {
            return Err(RpcError::NotFound {
                what: "profile".into(),
                id: input.profile_id,
            });
        }
        let origin = site(&input.url)?;
        let login_url = href(&input.url);
        let username = js_trim(&input.username).to_owned();
        if username.is_empty() {
            return Err(RpcError::Invalid {
                field: "username".into(),
                reason: "Give the username.".into(),
            });
        }
        if input.password.is_empty() {
            return Err(RpcError::Invalid {
                field: "password".into(),
                reason: "Give the password.".into(),
            });
        }
        let id = uuid::Uuid::new_v4().to_string();
        let row = NewSignInRow {
            id: id.clone(),
            profile_id: input.profile_id,
            origin,
            login_url,
            username,
            password: input.password,
            label: trimmed(input.label.flatten().as_deref()),
            at: now_timestamp(),
        };
        self.db.tx(|tx| sign_in::insert(tx, &row)).map_err(defect)?;
        self.found(&id)
    }

    pub fn update(&self, input: SignInChange) -> Result<SignIn, RpcError> {
        let username = input.username.as_deref().map(|u| js_trim(u).to_owned());
        if username.as_deref() == Some("") {
            return Err(RpcError::Invalid {
                field: "username".into(),
                reason: "Give the username.".into(),
            });
        }
        if input.password.as_deref() == Some("") {
            return Err(RpcError::Invalid {
                field: "password".into(),
                reason: "Give the password.".into(),
            });
        }
        let page = match &input.url {
            None => None,
            Some(u) => Some((site(u)?, href(u))),
        };
        let set = SignInSet {
            page,
            username,
            password: input.password,
            label: input.label.map(|l| trimmed(l.as_deref())),
            at: now_timestamp(),
        };
        let changed = self
            .db
            .tx(|tx| sign_in::update(tx, &input.id, &set))
            .map_err(defect)?;
        if !changed {
            return Err(not_found(&input.id));
        }
        self.found(&input.id)
    }

    pub fn remove(&self, id: &str) -> Result<(), RpcError> {
        if self.db.tx(|tx| sign_in::remove(tx, id)).map_err(defect)? {
            Ok(())
        } else {
            Err(not_found(id))
        }
    }

    /// The profile's sign-ins for the address's site (`Invalid` for one that isn't http(s)).
    pub fn for_site(&self, profile: &str, url: &str) -> Result<Vec<SignIn>, RpcError> {
        let origin = site(url)?;
        Ok(self
            .db
            .read(|c| sign_in::for_origin(c, profile, &origin))
            .map_err(defect)?
            .into_iter()
            .map(wire)
            .collect())
    }

    /// Types sign-in `id` into running Space `space`'s browser and submits it, on the driver's MCP session `key` (the
    /// caller's, so that a tab it named is its own): at `url` (its sign-in page, when left out) in a Chromium the
    /// server opens, or in the caller's `tab`, which must be on the sign-in's origin.
    pub async fn sign_in(
        &self,
        space: &str,
        key: &str,
        id: &str,
        url: Option<&str>,
        tab: SignInTab,
    ) -> Result<SignedIn, RpcError> {
        let s = self.found(id)?;
        let password = self
            .db
            .read(|c| sign_in::password(c, id))
            .map_err(defect)?
            .ok_or_else(|| not_found(id))?;
        let url = url.map_or_else(|| s.login_url.clone(), str::to_owned);
        if origin_of(&url).as_deref() != Some(s.origin.as_str()) {
            return Err(RpcError::Invalid {
                field: "url".into(),
                reason: format!("{url} isn't on {}, the sign-in's site.", s.origin),
            });
        }
        let spaces = self.spaces.clone();
        let (space_id, key_owned) = (space.to_owned(), key.to_owned());
        let call = move |tool: String, args: Value| {
            let spaces = spaces.clone();
            let (space_id, key) = (space_id.clone(), key_owned.clone());
            Box::pin(async move {
                spaces
                    .driver(
                        &space_id,
                        &key,
                        "tools/call",
                        &json!({"name": tool, "arguments": args}),
                    )
                    .await
            }) as futures_util::future::BoxFuture<'static, _>
        };
        let call: DriverCall<'_> = &call;
        let fresh = format!(
            "huntaway-sign-in-{}",
            &uuid::Uuid::new_v4().to_string()[..8]
        );
        let done = fill_sign_in(
            call,
            &Fill {
                url,
                origin: s.origin.clone(),
                username: s.username.clone(),
                password,
                fresh,
                session: tab.session,
                target_id: tab.target_id,
                tab_id: tab.tab_id,
            },
        )
        .await?;
        let at = now_timestamp();
        let _ = self.db.tx(|tx| sign_in::used(tx, id, &at));
        Ok(done)
    }
}
