//! Bringing the user's own sign-ins from a browser of this computer into a Space's: its cookies and local storage for the
//! sites they pick, never its saved passwords.

mod browsers;
pub mod bundle;
pub mod cookies;
pub mod sites;
mod storage;

use std::collections::HashMap;
use std::path::PathBuf;

use rusqlite::{Connection, params};

use browsers::{ALL, Browser};
use cookies::Read;
use sites::{host_of, is_identity_provider, is_of_a_sign_in, normal, site_of};
use storage::{File, Storage};

use super::spacesd::{Endpoint, Failed};
use super::wire::{Fields, Message};
use crate::app::Inner;
use crate::contract::types::{BringResult, BringSignIns, BrowserKind, BrowserSource, TeleportImport, TeleportSite, TeleportSites, WipeAfter};
use crate::error::{Error, Res, defect, invalid, not_found, unavailable};
use crate::platform::row::Rows;
use crate::platform::text::{hash, plural, random_hex};
use crate::platform::time;

const SERVICE: &str = "/cua.env.v1.TeleportService/";
const CHUNK: usize = 1024 * 1024;
const BUNDLE_VERSION: u64 = 1;
/// Of the whole session, rather than of a tab.
const SCOPE: u64 = 1;
const NOT_FOUND: u32 = 5;

/// Ends the Space's own browser, as one that is open writes its cookies over those that are brought.
const CLOSE_BROWSER: &str = r#"p='chrome|chromium|chromium-browse|firefox|firefox-bin|firefox-esr'
pgrep -x "$p" >/dev/null || exit 0
pkill -TERM -x "$p"
for i in $(seq 1 20); do pgrep -x "$p" >/dev/null || exit 0; sleep 0.5; done
pkill -KILL -x "$p"
for i in $(seq 1 10); do pgrep -x "$p" >/dev/null || exit 0; sleep 0.5; done
exit 3"#;

fn down(reason: impl Into<String>) -> Error {
    unavailable("teleport", reason)
}
/// Reads files where that holds nothing else up.
async fn reading<T: Send + 'static>(read: impl FnOnce() -> T + Send + 'static) -> Res<T> {
    tokio::task::spawn_blocking(read).await.map_err(|e| defect(e.to_string()))
}

/// The browsers here that have cookies, with their profiles.
pub async fn sources(app: &Inner) -> Res<Vec<BrowserSource>> {
    let config = app.config.clone();
    let source = move |b: &Browser| {
        let (_, profiles) = b.profiles(&config)?;
        Some(BrowserSource { key: b.key.into(), kind: b.kind, label: b.label.into(), profiles })
    };
    reading(move || ALL.iter().filter_map(source).collect()).await
}

/// What a profile has.
struct Profile {
    browser: &'static Browser,
    cookies: Read,
    storage: Storage,
}
fn storage_in(dir: &std::path::Path) -> Vec<File> {
    let all = std::fs::read_dir(dir.join("Local Storage/leveldb")).into_iter().flatten().flatten();
    let file = |e: std::fs::DirEntry| {
        let name = e.file_name().into_string().ok().filter(|n| [".log", ".ldb", ".sst"].iter().any(|end| n.ends_with(end)))?;
        Some(File { name, bytes: std::fs::read(e.path()).ok()? })
    };
    all.filter_map(file).collect()
}
async fn profile(app: &Inner, browser: &str, id: &str) -> Res<Profile> {
    let known = Browser::find(browser).ok_or_else(|| invalid("browser", format!("no browser {browser}")))?;
    let (config, profile) = (app.config.clone(), id.to_owned());
    let found = reading(move || {
        let (root, all) = known.profiles(&config)?;
        let dir: PathBuf = all.iter().any(|p| p.id == profile).then(|| Browser::dir(&root, &profile))?;
        let storage = if known.kind == BrowserKind::Firefox { vec![] } else { storage_in(&dir) };
        Some(Profile { browser: known, cookies: cookies::read(known.kind, &dir), storage: Storage::read(&storage) })
    });
    found.await?.ok_or_else(|| not_found("browser profile", &format!("{browser}/{id}")))
}
impl Profile {
    /// Its sites: those it seems signed in to first, then by how many cookies they have.
    fn sites(&self) -> Vec<TeleportSite> {
        let mut all: HashMap<String, TeleportSite> = HashMap::new();
        let mut count = |host: &str, add: &dyn Fn(&mut TeleportSite)| {
            let site = site_of(host);
            let new = || TeleportSite { identity_provider: is_identity_provider(&site), site: site.clone(), ..TeleportSite::default() };
            add(all.entry(site.clone()).or_insert_with(new));
        };
        for c in &self.cookies.all {
            count(&c.host, &|s| {
                s.cookie_count += 1;
                s.signed_in |= !s.identity_provider && is_of_a_sign_in(&c.name);
            });
        }
        for host in self.storage.origins().iter().map(|o| host_of(o.as_str())).filter(|h| !h.is_empty()) {
            count(&host, &|s| s.storage_count += 1);
        }
        let mut all: Vec<TeleportSite> = all.into_values().collect();
        all.sort_by(|a, b| (b.signed_in, b.cookie_count).cmp(&(a.signed_in, a.cookie_count)).then_with(|| a.site.cmp(&b.site)));
        all
    }
}

pub async fn sites(app: &Inner, browser: &str, id: &str) -> Res<TeleportSites> {
    let profile = profile(app, browser, id).await?;
    Ok(TeleportSites { browser: browser.into(), kind: profile.browser.kind, profile: id.into(), sites: profile.sites() })
}

/// Sends a bundle in parts: what the Space took of it, and what it didn't.
async fn send(app: &Inner, at: &Endpoint, import: &str, browser: &str, bundle: &[u8], until: Option<i64>) -> Res<(Vec<String>, Vec<String>)> {
    let last = bundle.len().div_ceil(CHUNK).saturating_sub(1);
    let mut taken = (vec![], vec![]);
    for (n, part) in bundle.chunks(CHUNK).enumerate() {
        let offset = u64::try_from(n * CHUNK).unwrap_or(u64::MAX);
        let mut message = Message::default().bytes(1, import).bytes(2, browser).uint(3, SCOPE).uint(4, offset);
        if n == last {
            let options = Message::default().uint(4, until.map_or(0, i64::unsigned_abs));
            message = message.uint(6, 1).bytes(7, hash(bundle)).message(8, &options);
        }
        let path = format!("{SERVICE}ImportSession");
        let refused = |f: Failed| down(format!("the Space's spacesd refused the sign-ins ({})", f.why));
        let said = at.call(&app.spaces.http, &path, message.bytes(5, part)).await.map_err(refused)?;
        let odd = || down("the Space's spacesd gave an answer the teleport didn't understand");
        let said = Fields::read(&said).ok_or_else(odd)?;
        if let Some(result) = said.bytes(3) {
            let result = Fields::read(result).ok_or_else(odd)?;
            taken = (result.texts(1), result.texts(2));
        }
    }
    Ok(taken)
}

pub async fn bring(app: &Inner, asked: BringSignIns) -> Res<BringResult> {
    let space = super::find(app, &asked.id).await?;
    let profile = profile(app, &asked.browser, &asked.profile).await?;
    let browser = profile.browser;
    let mut wanted: Vec<String> = vec![];
    for site in asked.sites.iter().map(|s| normal(s)).filter(|s| !s.is_empty()) {
        if !wanted.contains(&site) {
            wanted.push(site);
        }
    }
    let known = profile.sites();
    let strange: Vec<&str> = wanted.iter().map(String::as_str).filter(|w| !known.iter().any(|s| s.site == *w)).collect();
    if !strange.is_empty() {
        return Err(invalid("sites", format!("not sites of this profile: {}", strange.join(", "))));
    }
    if wanted.is_empty() {
        return Err(invalid("sites", "pick at least one site"));
    }
    let at = super::endpoint(app, &space.id).await?;

    let ask = Message::default().bytes(1, browser.app).uint(2, SCOPE);
    let refused = |f: Failed| down(format!("the Space's spacesd refused the teleport manifest ({})", f.why));
    let manifest = at.call(&app.spaces.http, &format!("{SERVICE}GetManifest"), ask).await.map_err(refused)?;
    let cannot = |why: &str| down(format!("the Space can't take {} sign-ins{why}", browser.app));
    let manifest = Fields::read(&manifest).ok_or_else(|| cannot(""))?;
    if manifest.uint(1) == 0 {
        return Err(cannot(&format!(": {}", manifest.texts(2).first().map(String::as_str).unwrap_or_default())));
    }
    if manifest.uint(5) != BUNDLE_VERSION {
        let wants = manifest.uint(5);
        return Err(down(format!("the Space wants teleport bundle version {wants}, and this server makes version {BUNDLE_VERSION}")));
    }

    let opened = cookies::opened(browser, &profile.cookies, |host| wanted.contains(&site_of(host))).await;
    let storage = profile.storage.items(|origin| wanted.contains(&site_of(&host_of(origin))));
    let mut skipped = vec![];
    if opened.app_bound > 0 {
        skipped.push(format!("{} app-bound (v20), which only {} itself can read", plural(opened.app_bound, "cookie"), browser.label));
    }
    if opened.unread > 0 {
        let cookies = plural(opened.unread, "cookie");
        skipped.push(format!("{cookies} couldn't be decrypted ({}'s Safe Storage key isn't in the keyring, or doesn't fit)", browser.label));
    }
    if opened.cookies.is_empty() && storage.is_empty() {
        let why = if skipped.is_empty() { String::new() } else { format!(": {}", skipped.join("; ")) };
        return Err(invalid("sites", format!("nothing to send for those sites{why}")));
    }
    if !super::bash(app, &space.id, CLOSE_BROWSER, 30).await?.ok() {
        return Err(down("The Space's browser didn't close, so its sign-ins weren't replaced. Close it in the Space and try again."));
    }

    let bundle = bundle::pack(browser.app, &opened.cookies, &storage);
    let import_id = random_hex(12);
    let until = match asked.wipe_after.unwrap_or_default() {
        WipeAfter::Never => None,
        WipeAfter::Hour => Some(time::now_ms() + 3_600_000),
        WipeAfter::Day => Some(time::now_ms() + 86_400_000),
    };
    let (imported, more) = send(app, &at, &import_id, browser.app, &bundle, until).await?;
    skipped.extend(more);
    let label = if wanted.len() <= 3 { wanted.join(", ") } else { format!("{} and {} more", wanted[..2].join(", "), wanted.len() - 2) };
    let import = TeleportImport {
        import_id,
        space_id: space.id,
        app: browser.app.into(),
        label,
        site_count: i64::try_from(wanted.len()).unwrap_or(i64::MAX),
        expires_at: until.map(time::iso),
        created_at: time::now(),
    };
    app.tx(|t| {
        t.run(
            "INSERT INTO space_teleports (import_id, space_id, app, label, site_count, expires_at, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![import.import_id, import.space_id, import.app, import.label, import.site_count, import.expires_at, import.created_at],
        )
    })?;
    Ok(BringResult { import, imported, skipped })
}

/// What was brought into a Space, the last first.
pub fn imports(c: &Connection, space: &str) -> Res<Vec<TeleportImport>> {
    c.rows("SELECT * FROM space_teleports WHERE space_id = ? ORDER BY created_at DESC", [space])
}
pub fn forget_space(c: &Connection, space: &str) -> Res<()> {
    c.run("DELETE FROM space_teleports WHERE space_id = ?", [space]).map(drop)
}
/// Takes sign-ins out of their Space again.
pub async fn remove(app: &Inner, id: &str) -> Res<()> {
    let import: Option<TeleportImport> = app.read(|t| t.row("SELECT * FROM space_teleports WHERE import_id = ?", [id]))?;
    let import = import.ok_or_else(|| not_found("teleport", id))?;
    match super::endpoint(app, &import.space_id).await {
        Ok(at) => {
            let done = at.call(&app.spaces.http, &format!("{SERVICE}WipeImport"), Message::default().bytes(1, id)).await;
            if let Err(f) = done
                && f.status != NOT_FOUND
            {
                return Err(down(format!("the Space's spacesd couldn't remove the sign-ins ({})", f.why)));
            }
        }
        // They went with it.
        Err(Error::NotFound { .. }) => {}
        Err(e) => return Err(e),
    }
    app.tx(|t| t.run("DELETE FROM space_teleports WHERE import_id = ?", [id]).map(drop))
}
