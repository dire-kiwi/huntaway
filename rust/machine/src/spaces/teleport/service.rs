//! Teleport (apps/server/src/spaces/Teleport.ts, HE-49): bring a host browser profile's sign-ins into a Space. Reads
//! the host's Chrome/Chromium or Firefox profile (its `Cookies` SQLite and `Local Storage/leveldb`, or
//! `cookies.sqlite`), groups them by site, and (once the user picks) decrypts the chosen sites, closes the Space's
//! browser, builds a `cua-teleport-bundle` and uploads it to the Space's spacesd (`cua.env.v1.TeleportService`):
//! `GetManifest`, then `ImportSession` in chunks of at most 4 MiB, committed with the bundle's SHA-256 and an optional
//! self-wipe time. The `import_id` is kept (`space_teleports`) so "Remove sign-ins" can `WipeImport`. Saved passwords
//! are not moved (Sign-ins, HE-48, do those).
//!
//! Nothing is decrypted to list sites: the counts come from the cookie rows' `host_key`/`name` alone. Cookie values are
//! decrypted only for the sites the user sends, and never logged, returned or stored on the host.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{
    BringResult, BringSignIns, BrowserKind, BrowserProfile, BrowserSource, TeleportImport,
    TeleportSite, TeleportSites, WipeAfter,
};
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::space_teleport::{self as repo, SpaceTeleportRow};
use indexmap::{IndexMap, IndexSet};
use rusqlite::types::ValueRef;
use sha2::{Digest, Sha256};

use super::browsers::{
    BrowserCatalog, CATALOG, catalog_for, chromium_profiles, firefox_profiles, roots_of,
};
use super::bundle::{
    BundleFile, CookieRow, StorageItem, json_bytes, manifest_value, sign_in_entries, tar,
};
use super::crypto::{
    DIGEST_VERSION, Key, V10_PASSWORD, decrypt_value, derive_key, secret_tool_args, version_of,
};
use super::sites::{is_identity_provider, looks_signed_in, normalize_host, origin_host, site_of};
use super::storage::{StorageFile, storage_items, storage_origins};
use super::wire::{
    BUNDLE_VERSION, CHUNK_BYTES, Commit, GET_MANIFEST, IMPORT_SESSION, ImportChunk, NOT_FOUND,
    Unframed, WIPE_IMPORT, header_refusal, import_request, manifest_request, parse_import,
    parse_manifest, parse_wipe, unframe, wipe_request,
};
use crate::spaces::SpaceAccess;

/// Chrome's epoch offset: microseconds between 1601-01-01 and 1970-01-01.
const CHROME_EPOCH_MICROS: f64 = 11_644_473_600.0 * 1_000_000.0;

/// The `moz_cookies` schema version (`PRAGMA user_version`) from which `expiry` is in milliseconds (Firefox 142).
pub const FIREFOX_MS_EXPIRY: f64 = 16.0;

/// Closes the Space's browsers and waits for them to exit: TERM, up to 10 s, then KILL, up to 5 s more; exits 3 if one
/// is still running. Matched exactly on process names (`comm`, 15 characters: `chromium-browser` is
/// `chromium-browse`), so neither this command's own shell nor anything else that mentions a browser is hit.
pub const CLOSE_BROWSER: &str =
    "p='chrome|chromium|chromium-browse|firefox|firefox-bin|firefox-esr'
pgrep -x \"$p\" >/dev/null || exit 0
pkill -TERM -x \"$p\"
for i in $(seq 1 20); do pgrep -x \"$p\" >/dev/null || exit 0; sleep 0.5; done
pkill -KILL -x \"$p\"
for i in $(seq 1 10); do pgrep -x \"$p\" >/dev/null || exit 0; sleep 0.5; done
exit 3";

/// Why a teleport call failed: one of the contract's errors, or a defect (the database).
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    Error(RpcError),
    Defect(String),
}

impl From<RpcError> for Fail {
    fn from(e: RpcError) -> Self {
        Fail::Error(e)
    }
}

fn unavailable(reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::Unavailable {
        what: "teleport".into(),
        reason: reason.into(),
    })
}

fn invalid(field: &str, reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::Invalid {
        field: field.into(),
        reason: reason.into(),
    })
}

fn not_found(what: &str, id: impl Into<String>) -> Fail {
    Fail::Error(RpcError::NotFound {
        what: what.into(),
        id: id.into(),
    })
}

fn defect(e: impl std::fmt::Display) -> Fail {
    Fail::Defect(format!("database: {e}"))
}

/// A Chromium-family browser's libsecret Safe Storage secret, by its `application` (`secret-tool lookup application
/// <name>`): swapped in tests, which never ask this machine's keyring.
pub trait Keyring: Send + Sync {
    fn lookup<'a>(&'a self, application: &'a str) -> BoxFuture<'a, Option<String>>;
}

/// The machine's `secret-tool`.
pub struct SecretTool;

impl Keyring for SecretTool {
    fn lookup<'a>(&'a self, application: &'a str) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            let run = tokio::process::Command::new("secret-tool")
                .args(secret_tool_args(application))
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output();
            let out = tokio::time::timeout(Duration::from_secs(30), run)
                .await
                .ok()?
                .ok()?;
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        })
    }
}

/// A cookie row as read from a Cookies database (Chromium: `encrypted_value`; Firefox: a plain `value`).
#[derive(Debug, Clone, PartialEq)]
pub struct CookieRead {
    pub host_key: String,
    pub name: String,
    pub encrypted_value: Vec<u8>,
    pub value: String,
    pub path: String,
    /// Read as text: Chrome's microseconds since 1601 overflow a JavaScript number's integers.
    pub expires_utc: String,
    pub is_secure: f64,
    pub is_httponly: f64,
    pub samesite: f64,
}

/// A cookie's SameSite as Chrome's row has it: 0 none, 1 lax, 2 strict, anything else unspecified (-1). Firefox's
/// `SAMESITE_UNSET` is 256: as Strict, the cookie would stop going with cross-site navigations.
pub fn same_site_of(n: f64) -> i64 {
    if n == 0.0 || n == 1.0 || n == 2.0 {
        n as i64
    } else {
        -1
    }
}

/// `Number(text)`: a number's text as JavaScript reads it ("" is 0, anything else that isn't one NaN).
fn js_number(text: &str) -> f64 {
    let t = text.trim();
    if t.is_empty() {
        return 0.0;
    }
    if t.bytes()
        .all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b))
    {
        t.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

/// `Math.round`.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// A Firefox cookie row (plaintext) as a bundle row: its expiry (unix seconds, or milliseconds from schema
/// [`FIREFOX_MS_EXPIRY`]) becomes Chrome's microseconds since 1601.
pub fn firefox_cookie(c: &CookieRead, schema: f64) -> CookieRow {
    let expiry = js_number(&c.expires_utc);
    let seconds = if schema >= FIREFOX_MS_EXPIRY {
        expiry / 1000.0
    } else {
        expiry
    };
    CookieRow {
        host_key: c.host_key.clone(),
        name: c.name.clone(),
        value: c.value.as_bytes().to_vec(),
        path: c.path.clone(),
        expires_utc: if expiry == 0.0 {
            0.0
        } else {
            js_round(seconds * 1_000_000.0) + CHROME_EPOCH_MICROS
        },
        is_secure: c.is_secure != 0.0,
        is_httponly: c.is_httponly != 0.0,
        samesite: same_site_of(c.samesite),
    }
}

/// A plain Chromium row (one Chrome hasn't encrypted): its expiry is already Chrome's.
fn chromium_cookie(c: &CookieRead, value: Vec<u8>) -> CookieRow {
    CookieRow {
        host_key: c.host_key.clone(),
        name: c.name.clone(),
        value,
        path: c.path.clone(),
        expires_utc: js_number(&c.expires_utc),
        is_secure: c.is_secure != 0.0,
        is_httponly: c.is_httponly != 0.0,
        samesite: same_site_of(c.samesite),
    }
}

/// A profile's directory under its browser's root (a Firefox profile's path may be absolute).
fn profile_dir(root: &str, profile: &str) -> String {
    if profile.starts_with('/') {
        profile.to_owned()
    } else {
        format!("{root}/{profile}")
    }
}

/// When the Space wipes a teleport itself: a wall-clock millisecond, or 0 for never.
fn wipe_after_ms(when: Option<WipeAfter>, now: u64) -> u64 {
    match when {
        Some(WipeAfter::Hour) => now + 3_600_000,
        Some(WipeAfter::Day) => now + 86_400_000,
        _ => 0,
    }
}

fn exists(p: &str) -> bool {
    Path::new(p).exists()
}

fn read_text(p: &str) -> Option<String> {
    std::fs::read(p)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The newest mtime (milliseconds) of a file, or -1 when it isn't there.
fn mtime(p: &str) -> i128 {
    match std::fs::metadata(p) {
        Ok(m) => m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as i128),
        Err(_) => -1,
    }
}

fn random_hex(bytes: usize) -> Result<String, Fail> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|e| Fail::Defect(e.to_string()))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn iso(ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(ms as i64)
        .map(huntaway_store::columns::timestamp)
        .unwrap_or_default()
}

fn import_of(r: SpaceTeleportRow) -> TeleportImport {
    TeleportImport {
        import_id: r.import_id,
        space_id: r.space_id,
        app: r.app,
        label: r.label,
        site_count: r.site_count,
        expires_at: r.expires_at,
        created_at: r.created_at,
    }
}

// ---- reading a profile (blocking: files and SQLite) ----

/// Whether a profile directory holds a cookie store (a config folder with no profile in it lists none).
fn has_cookies(b: &BrowserCatalog, dir: &str) -> bool {
    match b.kind {
        BrowserKind::Firefox => exists(&format!("{dir}/cookies.sqlite")),
        BrowserKind::Chromium => {
            exists(&format!("{dir}/Cookies")) || exists(&format!("{dir}/Network/Cookies"))
        }
    }
}

/// A browser's root (the first of `roots_of` that has a profile holding cookies) and those profiles.
fn profiles_of(
    b: &BrowserCatalog,
    home: &str,
    config_home: &str,
) -> Option<(String, Vec<BrowserProfile>)> {
    for root in roots_of(b, home, config_home) {
        if !exists(&root) {
            continue;
        }
        let listed = match b.kind {
            BrowserKind::Firefox => {
                firefox_profiles(read_text(&format!("{root}/profiles.ini")).as_deref())
            }
            BrowserKind::Chromium => {
                chromium_profiles(read_text(&format!("{root}/Local State")).as_deref())
            }
        };
        let profiles: Vec<_> = listed
            .into_iter()
            .filter(|p| has_cookies(b, &profile_dir(&root, &p.id)))
            .collect();
        if !profiles.is_empty() {
            return Some((root, profiles));
        }
    }
    None
}

/// The newest of a Chromium profile's cookie stores (`Cookies` or `Network/Cookies`), or Firefox's `cookies.sqlite`.
fn cookie_store(b: &BrowserCatalog, dir: &str) -> String {
    if b.kind == BrowserKind::Firefox {
        return format!("{dir}/cookies.sqlite");
    }
    let network = format!("{dir}/Network/Cookies");
    let plain = format!("{dir}/Cookies");
    if mtime(&network) > mtime(&plain) {
        network
    } else {
        plain
    }
}

/// A private folder under the system's temporary one, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Option<TempDir> {
        let dir = std::env::temp_dir().join(format!("huntaway-teleport-{}", random_hex(8).ok()?));
        std::fs::create_dir(&dir).ok()?;
        Some(TempDir(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Opens a copy of a SQLite database (so a running browser's lock doesn't matter) and reads with `read`; None when it
/// isn't there or the read fails.
fn with_db<A>(
    db_path: &str,
    read: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<A>,
) -> Option<A> {
    if !exists(db_path) {
        return None;
    }
    let dir = TempDir::new()?;
    let copy = dir.0.join("db.sqlite");
    std::fs::copy(db_path, &copy).ok()?;
    for suffix in ["-wal", "-shm"] {
        let mut to = copy.clone().into_os_string();
        to.push(suffix);
        let _ = std::fs::copy(format!("{db_path}{suffix}"), to);
    }
    let conn = rusqlite::Connection::open(&copy).ok()?;
    let out = read(&conn).ok();
    drop(conn);
    out
}

/// Whether a Chromium `cookies` table has CHIPS's `top_frame_site_key` (older databases don't).
fn has_partitions(conn: &rusqlite::Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT count(*) AS n FROM pragma_table_info('cookies') WHERE name = 'top_frame_site_key'",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n == 1)
}

fn text_col(r: &rusqlite::Row, i: usize) -> rusqlite::Result<String> {
    r.get::<_, String>(i)
}

fn number_col(r: &rusqlite::Row, i: usize) -> rusqlite::Result<f64> {
    match r.get_ref(i)? {
        ValueRef::Integer(n) => Ok(n as f64),
        ValueRef::Real(n) => Ok(n),
        _ => Err(rusqlite::Error::InvalidColumnType(
            i,
            "a number".into(),
            rusqlite::types::Type::Null,
        )),
    }
}

fn blob_col(r: &rusqlite::Row, i: usize) -> rusqlite::Result<Vec<u8>> {
    match r.get_ref(i)? {
        ValueRef::Blob(b) => Ok(b.to_vec()),
        _ => Err(rusqlite::Error::InvalidColumnType(
            i,
            "a blob".into(),
            rusqlite::types::Type::Null,
        )),
    }
}

// Only a profile's own first-party cookies are read: not partitioned ones (Firefox's Total Cookie Protection,
// `originAttributes` `^partitionKey=…`; Chromium's CHIPS, `top_frame_site_key`), nor a Firefox container's
// (`^userContextId=…`). The bundle's rows are first-party, so a partitioned twin of a cookie, or another container's
// account, would be sent as that cookie and could replace it.

/// Just each cookie's host and name, for counting a profile's sites. A row that doesn't read leaves none.
fn cookie_names(b: &BrowserCatalog, dir: &str) -> Vec<(String, String)> {
    let path = cookie_store(b, dir);
    let firefox = b.kind == BrowserKind::Firefox;
    with_db(&path, |conn| {
        let sql = if firefox {
            "SELECT host AS host_key, name FROM moz_cookies WHERE originAttributes = ''"
        } else if has_partitions(conn)? {
            "SELECT host_key, name FROM cookies WHERE top_frame_site_key = ''"
        } else {
            "SELECT host_key, name FROM cookies"
        };
        let mut stmt = conn.prepare(sql)?;
        stmt.query_map([], |r| Ok((text_col(r, 0)?, text_col(r, 1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()
    })
    .unwrap_or_default()
}

/// A profile's cookie rows, and its database's version (Chromium's `meta` row; Firefox's `user_version`; 0 if none).
fn cookie_rows(b: &BrowserCatalog, dir: &str) -> (Vec<CookieRead>, f64) {
    let path = cookie_store(b, dir);
    let firefox = b.kind == BrowserKind::Firefox;
    let read = |r: &rusqlite::Row| -> rusqlite::Result<CookieRead> {
        Ok(CookieRead {
            host_key: text_col(r, 0)?,
            name: text_col(r, 1)?,
            encrypted_value: blob_col(r, 2)?,
            value: text_col(r, 3)?,
            path: text_col(r, 4)?,
            expires_utc: text_col(r, 5)?,
            is_secure: number_col(r, 6)?,
            is_httponly: number_col(r, 7)?,
            samesite: number_col(r, 8)?,
        })
    };
    let got = with_db(&path, |conn| {
        let (rows_sql, meta_sql) = if firefox {
            (
                "SELECT host AS host_key, name, CAST('' AS BLOB) AS encrypted_value, value, path,
                 CAST(expiry AS TEXT) AS expires_utc, isSecure AS is_secure, isHttpOnly AS is_httponly, sameSite AS samesite
                 FROM moz_cookies WHERE originAttributes = ''",
                "SELECT CAST(user_version AS TEXT) AS value FROM pragma_user_version",
            )
        } else if has_partitions(conn)? {
            (
                "SELECT host_key, name, encrypted_value, CAST(value AS TEXT) AS value, path,
                 CAST(expires_utc AS TEXT) AS expires_utc, is_secure, is_httponly, samesite FROM cookies
                 WHERE top_frame_site_key = ''",
                "SELECT CAST(value AS TEXT) AS value FROM meta WHERE key = 'version'",
            )
        } else {
            (
                "SELECT host_key, name, encrypted_value, CAST(value AS TEXT) AS value, path,
                 CAST(expires_utc AS TEXT) AS expires_utc, is_secure, is_httponly, samesite FROM cookies",
                "SELECT CAST(value AS TEXT) AS value FROM meta WHERE key = 'version'",
            )
        };
        let mut stmt = conn.prepare(rows_sql)?;
        // A row of the wrong shape fails the whole read, as the TypeScript's decode of the rows does.
        let rows: Option<Vec<CookieRead>> = stmt
            .query_map([], |r| Ok(read(r).ok()))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .collect();
        let mut meta = conn.prepare(meta_sql)?;
        let version: Option<Option<String>> = meta
            .query_map([], |r| Ok(r.get::<_, String>(0).ok()))?
            .next()
            .transpose()?;
        Ok((rows, version))
    });
    match got {
        None => (Vec::new(), 0.0),
        Some((rows, version)) => {
            let v = match version {
                Some(Some(t)) => js_number(&t),
                _ => 0.0,
            };
            (rows.unwrap_or_default(), if v.is_nan() { 0.0 } else { v })
        }
    }
}

/// A Chromium profile's `Local Storage/leveldb` files (Firefox's localStorage isn't read yet).
fn storage_files(b: &BrowserCatalog, dir: &str) -> Vec<StorageFile> {
    if b.kind == BrowserKind::Firefox {
        return Vec::new();
    }
    let ldb = format!("{dir}/Local Storage/leveldb");
    let Ok(entries) = std::fs::read_dir(&ldb) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !(name.ends_with(".log") || name.ends_with(".ldb") || name.ends_with(".sst")) {
            continue;
        }
        if let Ok(bytes) = std::fs::read(e.path()) {
            out.push(StorageFile { name, bytes });
        }
    }
    out
}

/// A profile's sites: its cookies' and localStorage origins' hosts, grouped by `site_of`.
fn site_list(b: &BrowserCatalog, dir: &str) -> Vec<TeleportSite> {
    struct Group {
        names: Vec<String>,
        cookies: i64,
        storage: i64,
    }
    let cookies = cookie_names(b, dir);
    let files = storage_files(b, dir);
    let mut by_domain: IndexMap<String, Group> = IndexMap::new();
    fn bump<'a>(by_domain: &'a mut IndexMap<String, Group>, host: &str) -> &'a mut Group {
        by_domain.entry(site_of(host)).or_insert_with(|| Group {
            names: Vec::new(),
            cookies: 0,
            storage: 0,
        })
    }
    for (host, name) in cookies {
        let g = bump(&mut by_domain, &host);
        g.cookies += 1;
        g.names.push(name);
    }
    for origin in storage_origins(&files) {
        let h = origin_host(&origin);
        if !h.is_empty() {
            bump(&mut by_domain, &h).storage += 1;
        }
    }
    let mut list: Vec<TeleportSite> = by_domain
        .into_iter()
        .map(|(site, g)| {
            let provider = is_identity_provider(&site);
            TeleportSite {
                signed_in: looks_signed_in(&g.names) && !provider,
                identity_provider: provider,
                site,
                cookie_count: g.cookies,
                storage_count: g.storage,
            }
        })
        .collect();
    list.sort_by(|a, b| {
        if a.signed_in == b.signed_in {
            b.cookie_count.cmp(&a.cookie_count)
        } else if a.signed_in {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    });
    list
}

/// The cookies of the wanted sites decrypted into bundle rows; a v20 or undecryptable row is left out (counted).
struct Decrypted {
    cookies: Vec<CookieRow>,
    app_bound: usize,
    unread: usize,
}

/// The teleport service: over the Spaces (`SpaceAccess`), the board's database and the host's home.
pub struct Teleport {
    spaces: Arc<dyn SpaceAccess>,
    db: Arc<Db>,
    home: String,
    config_home: String,
    keyring: Arc<dyn Keyring>,
    http: reqwest::Client,
}

impl Teleport {
    /// Teleport over `spaces` and `db`, reading browsers under `home` and `config_home` (`$XDG_CONFIG_HOME`, else
    /// `~/.config`), with this machine's `secret-tool` for `v11` keys ([`Teleport::with_keyring`] swaps it).
    pub fn new(
        spaces: Arc<dyn SpaceAccess>,
        db: Arc<Db>,
        home: &Path,
        config_home: &Path,
    ) -> Teleport {
        // What answers on a Space's port is the Space's to choose: the server never follows it somewhere else.
        let http = huntaway_platform::http::builder()
            .redirect(reqwest::redirect::Policy::custom(|a| {
                a.error("redirects are refused")
            }))
            .build()
            .expect("an HTTP client");
        Teleport {
            spaces,
            db,
            home: home.to_string_lossy().into_owned(),
            config_home: config_home.to_string_lossy().into_owned(),
            keyring: Arc::new(SecretTool),
            http,
        }
    }

    /// The same with another keyring (tests).
    pub fn with_keyring(mut self, keyring: Arc<dyn Keyring>) -> Teleport {
        self.keyring = keyring;
        self
    }

    async fn blocking<A: Send + 'static>(f: impl FnOnce() -> A + Send + 'static) -> A {
        tokio::task::spawn_blocking(f)
            .await
            .expect("a teleport read doesn't panic")
    }

    /// The browsers on the host that runs the server, with their profiles.
    pub async fn sources(&self) -> Vec<BrowserSource> {
        let (home, config_home) = (self.home.clone(), self.config_home.clone());
        Self::blocking(move || {
            CATALOG
                .iter()
                .filter_map(|b| {
                    let (_, profiles) = profiles_of(b, &home, &config_home)?;
                    Some(BrowserSource {
                        key: b.key.into(),
                        kind: b.kind,
                        label: b.label.into(),
                        profiles,
                    })
                })
                .collect()
        })
        .await
    }

    /// A browser profile's catalog entry and folder.
    async fn resolve(
        &self,
        browser: &str,
        profile: &str,
    ) -> Result<(&'static BrowserCatalog, String), Fail> {
        let Some(b) = catalog_for(browser) else {
            return Err(invalid("browser", format!("no browser {browser}")));
        };
        let (home, config_home, wanted) = (
            self.home.clone(),
            self.config_home.clone(),
            profile.to_owned(),
        );
        let dir = Self::blocking(move || {
            let (root, profiles) = profiles_of(b, &home, &config_home)?;
            if !profiles.iter().any(|p| p.id == wanted) {
                return None;
            }
            let dir = profile_dir(&root, &wanted);
            exists(&dir).then_some(dir)
        })
        .await;
        dir.map(|d| (b, d))
            .ok_or_else(|| not_found("browser profile", format!("{browser}/{profile}")))
    }

    /// The sites a browser profile holds, with cookie counts; nothing decrypted.
    pub async fn sites(&self, browser: &str, profile: &str) -> Result<TeleportSites, Fail> {
        let (b, dir) = self.resolve(browser, profile).await?;
        let sites = Self::blocking(move || site_list(b, &dir)).await;
        Ok(TeleportSites {
            browser: browser.into(),
            kind: b.kind,
            profile: profile.into(),
            sites,
        })
    }

    async fn decrypt(
        &self,
        b: &BrowserCatalog,
        rows: Vec<CookieRead>,
        version: f64,
        wanted: &IndexSet<String>,
    ) -> Decrypted {
        // Picked by the rule the sites were listed by: a site nested under another is its own, and isn't sent with it.
        let keep: Vec<CookieRead> = rows
            .into_iter()
            .filter(|c| wanted.contains(&site_of(&c.host_key)))
            .collect();
        if b.kind == BrowserKind::Firefox {
            return Decrypted {
                cookies: keep.iter().map(|c| firefox_cookie(c, version)).collect(),
                app_bound: 0,
                unread: 0,
            };
        }
        let require_digest = version >= DIGEST_VERSION as f64;
        let mut out = Decrypted {
            cookies: Vec::new(),
            app_bound: 0,
            unread: 0,
        };
        // Each Safe Storage key is derived at most once; v11 needs the libsecret secret.
        let mut v10: Option<Key> = None;
        let mut v11: Option<Key> = None;
        let mut v11_tried = false;
        for c in &keep {
            if c.encrypted_value.is_empty() {
                // A plain row Chrome hasn't encrypted.
                if !c.value.is_empty() {
                    out.cookies
                        .push(chromium_cookie(c, c.value.as_bytes().to_vec()));
                }
                continue;
            }
            let key = match version_of(&c.encrypted_value) {
                Some("v20") => {
                    out.app_bound += 1;
                    continue;
                }
                None => {
                    out.unread += 1;
                    continue;
                }
                Some("v10") => Some(*v10.get_or_insert_with(|| derive_key(V10_PASSWORD))),
                Some(_) => {
                    if !v11_tried {
                        v11_tried = true;
                        // Each Chromium-family browser keeps its own Safe Storage secret, by its product name.
                        let secret = match b.keyring {
                            Some(app) => self.keyring.lookup(app).await,
                            None => None,
                        };
                        let value = secret
                            .as_deref()
                            .map(|s| s.trim_end_matches(['\r', '\n']))
                            .unwrap_or("");
                        if !value.is_empty() {
                            v11 = Some(derive_key(value.as_bytes()));
                        }
                    }
                    v11
                }
            };
            let Some(key) = key else {
                out.unread += 1;
                continue;
            };
            match decrypt_value(&key, &c.host_key, &c.encrypted_value, require_digest) {
                Some(plain) => out.cookies.push(chromium_cookie(c, plain)),
                None => out.unread += 1,
            }
        }
        out
    }

    /// One gRPC-Web call to the Space's spacesd: its answer's message, or why it refused.
    async fn grpc(
        &self,
        port: u16,
        token: &str,
        path: &str,
        body: Vec<u8>,
    ) -> Result<Vec<u8>, String> {
        let sent = self
            .http
            .post(format!("http://127.0.0.1:{port}{path}"))
            .header("authorization", format!("Bearer {token}"))
            .header("x-grpc-web", "1")
            .header("accept", "application/grpc-web+proto")
            .header("content-type", "application/grpc-web+proto")
            .body(body)
            .send()
            .await;
        let Ok(r) = sent else {
            return Err("spacesd isn't answering".into());
        };
        let status = r.status().as_u16();
        let header = |name: &str| {
            r.headers()
                .get(name)
                .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        };
        let refused = header_refusal(
            header("grpc-status").as_deref(),
            header("grpc-message").as_deref(),
        );
        let Ok(buf) = r.bytes().await else {
            return Err("spacesd isn't answering".into());
        };
        if let Some(refused) = refused {
            return Err(refused);
        }
        if status != 200 {
            return Err(format!("spacesd answered {status}"));
        }
        match unframe(&buf) {
            Unframed::Message(m) => Ok(m),
            Unframed::Refused(why) => Err(why),
        }
    }

    /// Send the chosen sites into a Space.
    pub async fn bring(&self, input: &BringSignIns) -> Result<BringResult, Fail> {
        let space = self.spaces.find(&input.id).await?;
        let (b, dir) = self.resolve(&input.browser, &input.profile).await?;
        // Only sites the profile itself lists (what `sites` shows): whatever the dialog listed can be sent, and
        // nothing wider (`com`, `co.kr`) than a site of its own can be asked for.
        let listed: HashSet<String> = {
            let dir = dir.clone();
            Self::blocking(move || site_list(b, &dir)).await
        }
        .into_iter()
        .map(|s| s.site)
        .collect();
        let asked: IndexSet<String> = input
            .sites
            .iter()
            .map(|s| normalize_host(s))
            .filter(|s| !s.is_empty())
            .collect();
        let strange: Vec<&str> = asked
            .iter()
            .filter(|s| !listed.contains(*s))
            .map(String::as_str)
            .collect();
        if !strange.is_empty() {
            return Err(invalid(
                "sites",
                format!("not sites of this profile: {}", strange.join(", ")),
            ));
        }
        let wanted = asked;
        if wanted.is_empty() {
            return Err(invalid("sites", "pick at least one site"));
        }
        let ep = self.spaces.endpoint(&space.id).await?;
        let (port, token) = (ep.port, ep.token);
        let app = b.app.as_str();

        // Check the Space can take this bundle version before reading any secrets.
        let manifest = self
            .grpc(port, &token, GET_MANIFEST, manifest_request(app))
            .await
            .map_err(|r| {
                unavailable(format!(
                    "the Space's spacesd refused the teleport manifest ({r})"
                ))
            })?;
        let manifest = parse_manifest(&manifest);
        match &manifest {
            Some(m) if m.supported => {}
            _ => {
                return Err(unavailable(format!(
                    "the Space can't take {app} sign-ins{}",
                    manifest.map_or(String::new(), |m| format!(": {}", m.limitation))
                )));
            }
        }
        let bundle_version = manifest.map_or(0, |m| m.bundle_version);
        if bundle_version != BUNDLE_VERSION {
            return Err(unavailable(format!(
                "the Space wants teleport bundle version {bundle_version}, and this server makes version {BUNDLE_VERSION}"
            )));
        }

        let (rows, version) = {
            let dir = dir.clone();
            Self::blocking(move || cookie_rows(b, &dir)).await
        };
        let decrypted = self.decrypt(b, rows, version, &wanted).await;
        let files = {
            let dir = dir.clone();
            Self::blocking(move || storage_files(b, &dir)).await
        };
        let origin_set: HashSet<String> = storage_origins(&files)
            .into_iter()
            .filter(|o| wanted.contains(&site_of(&origin_host(o))))
            .collect();
        let storage: Vec<StorageItem> = storage_items(&files, &origin_set);
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let mut notes = Vec::new();
        if decrypted.app_bound != 0 {
            notes.push(format!(
                "{} cookie{} app-bound (v20), which only {} itself can read",
                decrypted.app_bound,
                plural(decrypted.app_bound),
                b.label
            ));
        }
        if decrypted.unread != 0 {
            notes.push(format!(
                "{} cookie{} couldn't be decrypted ({}'s Safe Storage key isn't in the keyring, or doesn't fit)",
                decrypted.unread,
                plural(decrypted.unread),
                b.label
            ));
        }
        if decrypted.cookies.is_empty() && storage.is_empty() {
            return Err(invalid(
                "sites",
                format!(
                    "nothing to send for those sites{}",
                    if notes.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", notes.join("; "))
                    }
                ),
            ));
        }

        // Close the Space's browser and wait for it to go, so the import doesn't race its shutdown (spacesd refuses
        // to close it on Linux, and its importer assumes the profile is free).
        let closed = self.spaces.bash(&space.id, CLOSE_BROWSER, 30).await?;
        if closed.code != 0 {
            return Err(unavailable(
                "The Space's browser didn't close, so its sign-ins weren't replaced. Close it in the Space and try again.",
            ));
        }

        let parts: Vec<BundleFile> = sign_in_entries(b.app, &decrypted.cookies, &storage)
            .iter()
            .map(|e| e.file())
            .collect();
        let sums: Vec<String> = parts
            .iter()
            .map(|f| hex(&Sha256::digest(&f.bytes)))
            .collect();
        let mut files = vec![BundleFile {
            path: "manifest.json".into(),
            mode: 0o644,
            bytes: json_bytes(&manifest_value(b.app, &parts, &sums)),
        }];
        files.extend(parts);
        let bundle = tar(&files);
        let sha = hex(&Sha256::digest(&bundle));
        let import_id = random_hex(12)?;
        let expires_ms = wipe_after_ms(input.wipe_after, now_ms());

        // Upload in chunks of CHUNK_BYTES, commit on the last.
        let mut offset = 0usize;
        let last = loop {
            let end = (offset + CHUNK_BYTES).min(bundle.len());
            let is_last = end >= bundle.len();
            let request = import_request(&ImportChunk {
                import_id: &import_id,
                app,
                offset: offset as u64,
                data: &bundle[offset..end],
                commit: is_last.then(|| Commit {
                    sha256: sha.clone(),
                    expires_at_ms: expires_ms,
                }),
            });
            let answer = self
                .grpc(port, &token, IMPORT_SESSION, request)
                .await
                .map_err(|r| {
                    unavailable(format!("the Space's spacesd refused the sign-ins ({r})"))
                })?;
            let Some(parsed) = parse_import(&answer) else {
                return Err(unavailable(
                    "the Space's spacesd gave an answer the teleport didn't understand",
                ));
            };
            if is_last {
                break parsed.result;
            }
            offset = end;
        };

        let sent: Vec<&String> = wanted.iter().collect();
        let label = if sent.len() <= 3 {
            sent.iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            format!("{}, {} and {} more", sent[0], sent[1], sent.len() - 2)
        };
        let record = SpaceTeleportRow {
            import_id,
            space_id: space.id.clone(),
            app: app.into(),
            label,
            site_count: sent.len() as i64,
            expires_at: (expires_ms != 0).then(|| iso(expires_ms)),
            created_at: huntaway_store::columns::now_timestamp(),
        };
        self.db
            .tx::<_, huntaway_store::Error>(|tx| repo::add(tx, &record))
            .map_err(defect)?;
        let (imported, skipped) =
            last.map_or((Vec::new(), Vec::new()), |r| (r.imported, r.skipped));
        notes.extend(skipped);
        Ok(BringResult {
            import: import_of(record),
            imported,
            skipped: notes,
        })
    }

    /// The teleports that landed in a Space, newest first.
    pub fn imports(&self, space_id: &str) -> Result<Vec<TeleportImport>, Fail> {
        let rows = self
            .db
            .read::<_, huntaway_store::Error>(|c| repo::for_space(c, space_id))
            .map_err(defect)?;
        Ok(rows.into_iter().map(import_of).collect())
    }

    /// Remove a teleport's sign-ins from its Space; gone already counts as removed.
    pub async fn remove(&self, import_id: &str) -> Result<(), Fail> {
        let record = self
            .db
            .read::<_, huntaway_store::Error>(|c| repo::get(c, import_id))
            .map_err(defect)?
            .ok_or_else(|| not_found("teleport", import_id))?;
        let ep = match self.spaces.endpoint(&record.space_id).await {
            Ok(ep) => Some(ep),
            Err(RpcError::NotFound { .. }) => None,
            Err(e) => return Err(e.into()),
        };
        if let Some(ep) = ep {
            match self
                .grpc(ep.port, &ep.token, WIPE_IMPORT, wipe_request(import_id))
                .await
            {
                // Gone already (the Space wiped it on expiry, or it restarted): still a removal for the board.
                Err(refused)
                    if !refused.starts_with(&format!("{NOT_FOUND}:")) && refused != NOT_FOUND =>
                {
                    return Err(unavailable(format!(
                        "the Space's spacesd couldn't remove the sign-ins ({refused})"
                    )));
                }
                Err(_) => {}
                Ok(m) => {
                    parse_wipe(&m);
                }
            }
        }
        self.db
            .tx::<_, huntaway_store::Error>(|tx| repo::remove(tx, import_id))
            .map_err(defect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_site_keeps_none_lax_and_strict_only() {
        assert_eq!(same_site_of(0.0), 0);
        assert_eq!(same_site_of(2.0), 2);
        assert_eq!(same_site_of(256.0), -1);
        assert_eq!(same_site_of(-1.0), -1);
    }

    #[test]
    fn firefox_expiries_become_chromes() {
        let c = CookieRead {
            host_key: ".example.com".into(),
            name: "sid".into(),
            encrypted_value: Vec::new(),
            value: "v".into(),
            path: "/".into(),
            expires_utc: "1795219200000".into(),
            is_secure: 1.0,
            is_httponly: 0.0,
            samesite: 256.0,
        };
        let ms = firefox_cookie(&c, 17.0);
        assert_eq!(
            ms.expires_utc,
            1_795_219_200_000_000.0 + CHROME_EPOCH_MICROS
        );
        assert_eq!(ms.samesite, -1);
        let s = firefox_cookie(
            &CookieRead {
                expires_utc: "1795219200".into(),
                ..c.clone()
            },
            15.0,
        );
        assert_eq!(s.expires_utc, ms.expires_utc);
        let session = firefox_cookie(
            &CookieRead {
                expires_utc: "0".into(),
                ..c
            },
            17.0,
        );
        assert_eq!(session.expires_utc, 0.0);
    }

    #[test]
    fn wipe_after_is_from_now() {
        assert_eq!(wipe_after_ms(None, 5), 0);
        assert_eq!(wipe_after_ms(Some(WipeAfter::Never), 5), 0);
        assert_eq!(wipe_after_ms(Some(WipeAfter::Hour), 5), 3_600_005);
        assert_eq!(wipe_after_ms(Some(WipeAfter::Day), 0), 86_400_000);
    }
}
