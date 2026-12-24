//! The sign-ins a profile's user saved for websites, which are typed for their agents. Their passwords are only ever read
//! here, to be typed.

use rusqlite::{Connection, params};

use super::fill::{Browser, Fill, Tab, origin_of};
use crate::app::Inner;
use crate::contract::types::{NewSignIn, SignIn, SignInChange, SignedIn};
use crate::error::{Error, Res, invalid, not_found};
use crate::platform::row::{Cols, Rows};
use crate::platform::text::{some, uuid};
use crate::platform::time;
use crate::profiles;

const SELECT: &str = "SELECT id, profile_id, origin, login_url, username, label, created_at, updated_at, last_used_at FROM sign_ins";

pub fn list(c: &Connection, profile: Option<&str>) -> Res<Vec<SignIn>> {
    c.rows(&format!("{SELECT} WHERE ?1 IS NULL OR profile_id = ?1 ORDER BY origin, username"), [profile])
}
fn need(c: &Connection, id: &str) -> Res<SignIn> {
    c.row(&format!("{SELECT} WHERE id = ?"), [id])?.ok_or_else(|| not_found("sign-in", id))
}
/// Those a profile has for the site of an address.
pub fn for_site(c: &Connection, profile: &str, origin: &str) -> Res<Vec<SignIn>> {
    c.rows(&format!("{SELECT} WHERE profile_id = ? AND origin = ? ORDER BY username"), [profile, origin])
}

/// An address's site, and it as it is kept.
fn page(url: &str) -> Res<(String, String)> {
    let origin = origin_of(url).ok_or_else(|| invalid("url", "Give the site's http:// or https:// address."))?;
    let whole = reqwest::Url::parse(url.trim()).map(String::from).unwrap_or_default();
    Ok((origin, whole))
}
fn username(given: &str) -> Res<String> {
    some(given).ok_or_else(|| invalid("username", "Give the username."))
}
fn password(given: &str) -> Res<&str> {
    if given.is_empty() { Err(invalid("password", "Give the password.")) } else { Ok(given) }
}

pub fn create(app: &Inner, asked: &NewSignIn) -> Res<SignIn> {
    app.tx(|t| {
        profiles::need(t, &asked.profile_id)?;
        let (origin, login_url) = page(&asked.url)?;
        let (id, now) = (uuid(), time::now());
        let row = Cols::new()
            .set("id", &id)
            .set("profile_id", &asked.profile_id)
            .set("origin", origin)
            .set("login_url", login_url)
            .set("username", username(&asked.username)?)
            .set("password", password(&asked.password)?)
            .set("label", asked.label.iter().flatten().next().and_then(|l| some(l)))
            .set("created_at", &now)
            .set("updated_at", &now);
        t.insert("sign_ins", &row)?;
        need(t, &id)
    })
}
pub fn update(app: &Inner, change: &SignInChange) -> Res<SignIn> {
    app.tx(|t| {
        let mut row = Cols::new();
        if let Some(name) = &change.username {
            row.put("username", username(name)?);
        }
        if let Some(secret) = &change.password {
            row.put("password", password(secret)?);
        }
        if let Some(url) = &change.url {
            let (origin, login_url) = page(url)?;
            row.put("origin", origin);
            row.put("login_url", login_url);
        }
        if let Some(label) = &change.label {
            row.put("label", label.as_deref().and_then(some));
        }
        row.put("updated_at", time::now());
        t.update("sign_ins", &change.id, &row)?;
        need(t, &change.id)
    })
}
pub fn remove(app: &Inner, id: &str) -> Res<()> {
    match app.tx(|t| t.run("DELETE FROM sign_ins WHERE id = ?", [id]))? {
        0 => Err(not_found("sign-in", id)),
        _ => Ok(()),
    }
}

/// Types one into a Space's browser: on its own sign-in page, or on another of its site's.
pub async fn sign_in(app: &Inner, space: &str, key: &str, id: &str, url: Option<&str>, tab: Tab) -> Res<SignedIn> {
    let (saved, secret) = app.read(|t| {
        let secret: Option<String> = t.one("SELECT password FROM sign_ins WHERE id = ?", [id])?;
        Ok((need(t, id)?, secret.unwrap_or_default()))
    })?;
    let url = url.unwrap_or(&saved.login_url);
    if origin_of(url).as_deref() != Some(&saved.origin) {
        return Err(Error::Invalid { field: "url".into(), reason: format!("{url} isn't on {}, the sign-in's site.", saved.origin) });
    }
    let fill = Fill { url, origin: &saved.origin, username: &saved.username, password: &secret };
    let done = Browser { app, space, key }.sign_in(&fill, tab, format!("huntaway-sign-in-{}", &uuid()[..8])).await?;
    app.tx(|t| t.run("UPDATE sign_ins SET last_used_at = ? WHERE id = ?", params![time::now(), id]))?;
    Ok(done)
}
