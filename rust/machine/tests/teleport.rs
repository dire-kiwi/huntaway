//! Teleport (apps/server/src/spaces/Teleport.test.ts, HE-49), over a fake Space (`SpaceAccess`) and a fake spacesd that
//! keeps each bundle (tests/support/spacesd.rs). Every profile is made in a temp folder: never this machine's browsers,
//! never its keyring.
//!
//! The TypeScript case: a current Firefox (147 and later keep profiles under `~/.config/mozilla/firefox`; from schema
//! 16, Firefox 142, `moz_cookies.expiry` is in milliseconds; `SAMESITE_UNSET` is 256), sending what `sites` lists,
//! `localhost` included, but nothing wider than a site of the profile's: not a partitioned or container cookie, nor a
//! site nested under a picked one by the public suffix list's private section. Then a Chromium profile (v10, v11 and
//! v20 values, the host_key digest, CHIPS partitions, localStorage), the refusals, and removing a teleport.

mod support;

use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use base64::Engine;
use futures_util::future::BoxFuture;
use huntaway_machine::spaces::teleport::bundle::tar_file;
use huntaway_machine::spaces::teleport::crypto::{V10_PASSWORD, derive_key};
use huntaway_machine::spaces::teleport::{CLOSE_BROWSER, Fail, Keyring, Teleport};
use huntaway_machine::spaces::{BashOutput, Endpoint, SpaceAccess};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{
    BringSignIns, BrowserKind, BrowserProfile, Space, SpaceState, WipeAfter,
};
use huntaway_protocol::errors::RpcError;
use serde_json::Value;
use sha2::{Digest, Sha256};
use support::spacesd::FakeSpacesd;

/// Chrome's epoch offset: microseconds between 1601 and 1970.
const CHROME_EPOCH_MICROS: f64 = 11644473600.0 * 1_000_000.0;
/// 2026-11-16T00:00:00Z, in milliseconds.
const EXPIRY_MS: i64 = 1795219200000;
const SPACE: &str = "abc12";

/// One Space, `Fox` (`abc12`), running, its spacesd the fake's; the commands run in it, answered with `code`.
struct FakeSpaces {
    port: u16,
    code: AtomicI32,
    bashed: Mutex<Vec<String>>,
}

impl FakeSpaces {
    fn new(port: u16) -> Arc<FakeSpaces> {
        Arc::new(FakeSpaces {
            port,
            code: AtomicI32::new(0),
            bashed: Mutex::new(Vec::new()),
        })
    }
}

fn no_space(id: &str) -> RpcError {
    RpcError::NotFound {
        what: "space".into(),
        id: id.into(),
    }
}

impl SpaceAccess for FakeSpaces {
    fn find<'a>(&'a self, space: &'a str) -> BoxFuture<'a, Result<Space, RpcError>> {
        Box::pin(async move {
            if space != SPACE && space != "Fox" {
                return Err(no_space(space));
            }
            Ok(Space {
                id: SPACE.into(),
                name: "Fox".into(),
                image: "huntaway-space:2-test".into(),
                state: SpaceState::Running,
                detail: None,
                direct: false,
                claude_config_id: None,
                codex_config_id: None,
                created_at: "2026-11-16T00:00:00.000Z".into(),
            })
        })
    }

    fn endpoint<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<Endpoint, RpcError>> {
        Box::pin(async move {
            if id != SPACE {
                return Err(no_space(id));
            }
            Ok(Endpoint {
                port: self.port,
                token: "space-token".into(),
            })
        })
    }

    fn bash<'a>(
        &'a self,
        id: &'a str,
        command: &'a str,
        _seconds: u64,
    ) -> BoxFuture<'a, Result<BashOutput, RpcError>> {
        Box::pin(async move {
            if id != SPACE {
                return Err(no_space(id));
            }
            self.bashed.lock().unwrap().push(command.into());
            Ok(BashOutput {
                code: self.code.load(Ordering::Relaxed),
                ..BashOutput::default()
            })
        })
    }
}

/// A keyring with one secret, by application, that says which it was asked for.
struct FakeKeyring {
    secrets: Vec<(&'static str, &'static str)>,
    asked: Mutex<Vec<String>>,
}

impl Keyring for FakeKeyring {
    fn lookup<'a>(&'a self, application: &'a str) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            self.asked.lock().unwrap().push(application.into());
            self.secrets
                .iter()
                .find(|(a, _)| *a == application)
                .map(|(_, s)| format!("{s}\n"))
        })
    }
}

fn db() -> Arc<Db> {
    Arc::new(Db::memory(Arc::new(Events::new())))
}

fn teleport(home: &Path, spaces: Arc<FakeSpaces>, keyring: Arc<FakeKeyring>) -> Teleport {
    Teleport::new(spaces, db(), home, &home.join(".config")).with_keyring(keyring)
}

fn keyring(secrets: Vec<(&'static str, &'static str)>) -> Arc<FakeKeyring> {
    Arc::new(FakeKeyring {
        secrets,
        asked: Mutex::new(Vec::new()),
    })
}

/// A Firefox profile under `<home>/.config/mozilla/firefox`, its cookies.sqlite at schema 17.
fn firefox_profile(home: &Path) {
    let root = home.join(".config/mozilla/firefox");
    std::fs::create_dir_all(root.join("abcd.default-release")).unwrap();
    std::fs::write(
        root.join("profiles.ini"),
        "[Profile0]\nName=default-release\nIsRelative=1\nPath=abcd.default-release\nDefault=1\n",
    )
    .unwrap();
    let conn =
        rusqlite::Connection::open(root.join("abcd.default-release/cookies.sqlite")).unwrap();
    conn.execute_batch(&format!(
        "PRAGMA user_version = 17;
         CREATE TABLE moz_cookies (id INTEGER PRIMARY KEY, originAttributes TEXT NOT NULL DEFAULT '', name TEXT, value TEXT,
           host TEXT, path TEXT, expiry INTEGER, lastAccessed INTEGER, creationTime INTEGER, isSecure INTEGER,
           isHttpOnly INTEGER, sameSite INTEGER);
         INSERT INTO moz_cookies (originAttributes, name, value, host, path, expiry, isSecure, isHttpOnly, sameSite)
           VALUES ('', 'sid', 'ex-secret', '.example.com', '/', {EXPIRY_MS}, 1, 1, 256),
                  ('', 'session', 'dev-secret', 'localhost', '/', {EXPIRY_MS}, 0, 1, 1),
                  ('^partitionKey=%28https%2Cother.example%29', 'sid', 'third-party', '.example.com', '/', {EXPIRY_MS}, 1, 1, 0),
                  ('^userContextId=2', 'sid', 'work-account', '.example.com', '/', {EXPIRY_MS}, 1, 1, 0),
                  ('', 'aws-sid', 'aws-secret', 'sts.amazonaws.com', '/', {EXPIRY_MS}, 1, 1, 0),
                  ('', 'bucket', 'bucket-secret', 'mybucket.s3.amazonaws.com', '/', {EXPIRY_MS}, 1, 1, 0);"
    ))
    .unwrap();
}

fn cookies_of(bundle: &[u8]) -> Vec<Value> {
    let text = tar_file(bundle, "cookies.json").expect("the bundle has cookies.json");
    serde_json::from_slice::<Vec<Value>>(text).unwrap()
}

fn decoded(v: &Value) -> String {
    let b = base64::engine::general_purpose::STANDARD
        .decode(v["value"].as_str().unwrap())
        .unwrap();
    String::from_utf8(b).unwrap()
}

fn bring(sites: &[&str], browser: &str, profile: &str) -> BringSignIns {
    BringSignIns {
        id: SPACE.into(),
        browser: browser.into(),
        profile: profile.into(),
        sites: sites.iter().map(|s| (*s).to_owned()).collect(),
        wipe_after: None,
    }
}

fn is_invalid(r: Result<impl std::fmt::Debug, Fail>, field: &str) -> String {
    match r {
        Err(Fail::Error(RpcError::Invalid { field: f, reason })) if f == field => reason,
        other => panic!("not Invalid on {field}: {other:?}"),
    }
}

#[tokio::test]
async fn reads_a_current_firefox_and_sends_what_sites_lists() {
    let home = tempfile::tempdir().unwrap();
    firefox_profile(home.path());
    let spacesd = FakeSpacesd::start().await;
    let spaces = FakeSpaces::new(spacesd.port);
    let t = teleport(home.path(), spaces.clone(), keyring(vec![]));

    let sources = t.sources().await;
    let firefox = sources
        .iter()
        .find(|s| s.key == "firefox")
        .expect("Firefox is offered");
    assert_eq!(firefox.kind, BrowserKind::Firefox);
    assert_eq!(
        firefox.profiles,
        [BrowserProfile {
            id: "abcd.default-release".into(),
            label: "default-release".into()
        }]
    );
    assert_eq!(
        sources.len(),
        1,
        "no other browser is in the home: {sources:?}"
    );

    let listed = t.sites("firefox", "abcd.default-release").await.unwrap();
    let mut counts: Vec<_> = listed
        .sites
        .iter()
        .map(|s| (s.site.as_str(), s.cookie_count))
        .collect();
    counts.sort();
    assert_eq!(
        counts,
        [
            ("amazonaws.com", 1),
            ("example.com", 1),
            ("localhost", 1),
            ("mybucket.s3.amazonaws.com", 1)
        ]
    );

    // Nothing wider than a site of the profile's: `com` isn't one.
    let wide = t
        .bring(&bring(&["com"], "firefox", "abcd.default-release"))
        .await;
    assert_eq!(is_invalid(wide, "sites"), "not sites of this profile: com");
    assert!(spacesd.teleports().is_empty());

    let r = t
        .bring(&bring(
            &["example.com", "localhost", "amazonaws.com"],
            "firefox",
            "abcd.default-release",
        ))
        .await
        .unwrap();
    assert_eq!(r.import.app, "firefox");
    assert_eq!(r.import.label, "example.com, localhost, amazonaws.com");
    assert_eq!(r.import.site_count, 3);
    assert_eq!(r.import.expires_at, None);
    assert_eq!(r.imported, ["cookies.json", "localstorage.json"]);
    assert!(r.skipped.is_empty());
    assert_eq!(*spaces.bashed.lock().unwrap(), [CLOSE_BROWSER]);

    let sent = spacesd.teleports();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].import_id, r.import.import_id);
    assert_eq!(sent[0].app, "firefox");
    let cookies = cookies_of(&sent[0].bundle);
    let sid = cookies.iter().find(|c| c["name"] == "sid").unwrap();
    // Milliseconds since 1970 → microseconds since 1601 (to within the double's rounding at that size).
    let want = EXPIRY_MS as f64 * 1000.0 + CHROME_EPOCH_MICROS;
    assert!(
        (sid["expires_utc"].as_f64().unwrap() - want).abs() <= 4.0,
        "{sid}"
    );
    // Firefox's SAMESITE_UNSET (256) is unspecified, not Strict; Lax stays Lax.
    assert_eq!(sid["samesite"], -1);
    let session = cookies.iter().find(|c| c["name"] == "session").unwrap();
    assert_eq!(session["samesite"], 1);
    // Only the first-party, default-container sid; and amazonaws.com without the bucket nested under it.
    let mut hosts: Vec<_> = cookies
        .iter()
        .map(|c| c["host_key"].as_str().unwrap())
        .collect();
    hosts.sort();
    assert_eq!(hosts, [".example.com", "localhost", "sts.amazonaws.com"]);
    assert_eq!(decoded(sid), "ex-secret");
    // The manifest comes first and names each entry's size and SHA-256.
    assert!(sent[0].bundle.starts_with(b"manifest.json\0"));
    let manifest: Value =
        serde_json::from_slice(tar_file(&sent[0].bundle, "manifest.json").unwrap()).unwrap();
    assert_eq!(manifest["provider_id"], "firefox");
    let entries = manifest["entries"].as_array().unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|e| e["rel_path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["firefox/tabs.json", "cookies.json", "localstorage.json"]
    );
    let cookies_bytes = tar_file(&sent[0].bundle, "cookies.json").unwrap();
    let sum: String = Sha256::digest(cookies_bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(entries[1]["sha256"], sum);
    assert_eq!(entries[1]["byte_len"], cookies_bytes.len());

    assert_eq!(t.imports(SPACE).unwrap(), std::slice::from_ref(&r.import));
}

/// A `v10`/`v11` value as Chrome writes it: the prefix, then AES-128-CBC over (from version 24) the host_key's SHA-256
/// and the value.
fn chrome_value(
    prefix: &[u8],
    secret: &[u8],
    host_key: &str,
    value: &str,
    digest: bool,
) -> Vec<u8> {
    let key = derive_key(secret);
    let mut plain = if digest {
        Sha256::digest(host_key.as_bytes()).to_vec()
    } else {
        Vec::new()
    };
    plain.extend_from_slice(value.as_bytes());
    let body = cbc::Encryptor::<aes::Aes128>::new(&key.into(), &[0x20u8; 16].into())
        .encrypt_padded_vec_mut::<Pkcs7>(&plain);
    [prefix.to_vec(), body].concat()
}

/// A LevelDB log with one batch of puts.
fn ldb_log(records: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut batch = vec![1u8, 0, 0, 0, 0, 0, 0, 0, records.len() as u8, 0, 0, 0];
    for (k, v) in records {
        batch.push(1);
        batch.push(k.len() as u8);
        batch.extend_from_slice(k);
        batch.push(v.len() as u8);
        batch.extend_from_slice(v);
    }
    let mut out = vec![0, 0, 0, 0, batch.len() as u8, (batch.len() >> 8) as u8, 1];
    out.extend(batch);
    out
}

/// A Google Chrome profile `Default` at Cookies version 24 with CHIPS's column: a v10 cookie on github.com, a v11 one
/// on figma.com (the keyring's `chrome` secret), an app-bound v20 one, a partitioned one, and localStorage.
fn chrome_profile(home: &Path) {
    let root = home.join(".config/google-chrome");
    let dir = root.join("Default");
    std::fs::create_dir_all(dir.join("Local Storage/leveldb")).unwrap();
    std::fs::write(
        root.join("Local State"),
        r#"{"profile":{"info_cache":{"Default":{"name":"Me","avatar_icon":"x"}}},"other":1}"#,
    )
    .unwrap();
    let conn = rusqlite::Connection::open(dir.join("Cookies")).unwrap();
    conn.execute_batch(
        "CREATE TABLE meta (key LONGVARCHAR NOT NULL UNIQUE PRIMARY KEY, value LONGVARCHAR);
         INSERT INTO meta VALUES ('version', '24');
         CREATE TABLE cookies (creation_utc INTEGER NOT NULL, host_key TEXT NOT NULL, top_frame_site_key TEXT NOT NULL,
           name TEXT NOT NULL, value TEXT NOT NULL, encrypted_value BLOB NOT NULL, path TEXT NOT NULL,
           expires_utc INTEGER NOT NULL, is_secure INTEGER NOT NULL, is_httponly INTEGER NOT NULL,
           samesite INTEGER NOT NULL);",
    )
    .unwrap();
    let add = |host: &str, top: &str, name: &str, plain: &str, enc: Vec<u8>, samesite: i64| {
        conn.execute(
            "INSERT INTO cookies VALUES (0, ?1, ?2, ?3, ?4, ?5, '/', 13410000000000000, 1, 1, ?6)",
            rusqlite::params![host, top, name, plain, enc, samesite],
        )
        .unwrap();
    };
    add(
        ".github.com",
        "",
        "user_session",
        "",
        chrome_value(b"v10", V10_PASSWORD, ".github.com", "gh-secret", true),
        1,
    );
    add(
        "figma.com",
        "",
        "auth",
        "",
        chrome_value(b"v11", b"chrome-secret", "figma.com", "fig-secret", true),
        0,
    );
    add(
        ".github.com",
        "",
        "bound",
        "",
        b"v20garbagegarbage".to_vec(),
        0,
    );
    add(
        ".github.com",
        "https://other.example",
        "user_session",
        "",
        chrome_value(b"v10", V10_PASSWORD, ".github.com", "third", true),
        0,
    );
    add("github.com", "", "theme", "dark", Vec::new(), 2);
    std::fs::write(
        dir.join("Local Storage/leveldb/000003.log"),
        ldb_log(&[
            (b"META:https://github.com", b"\x00meta"),
            (b"_https://github.com\x00\x01colour", b"\x01blue"),
            (b"_https://figma.com\x00\x01x", b"\x01y"),
        ]),
    )
    .unwrap();
    std::fs::write(dir.join("Local Storage/leveldb/LOG"), "not read").unwrap();
}

#[tokio::test]
async fn decrypts_a_chromium_profiles_chosen_sites() {
    let home = tempfile::tempdir().unwrap();
    chrome_profile(home.path());
    let spacesd = FakeSpacesd::start().await;
    let spaces = FakeSpaces::new(spacesd.port);
    let ring = keyring(vec![("chrome", "chrome-secret")]);
    let t = teleport(home.path(), spaces.clone(), ring.clone());

    let sources = t.sources().await;
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].key, "google-chrome");
    assert_eq!(
        sources[0].profiles,
        [BrowserProfile {
            id: "Default".into(),
            label: "Me".into()
        }]
    );

    let listed = t.sites("google-chrome", "Default").await.unwrap();
    assert_eq!(listed.kind, BrowserKind::Chromium);
    let github = listed
        .sites
        .iter()
        .find(|s| s.site == "github.com")
        .unwrap();
    // The partitioned twin isn't counted; localStorage's origin is.
    assert_eq!(
        (github.cookie_count, github.storage_count, github.signed_in),
        (3, 1, true)
    );
    // Listing decrypts nothing, so the keyring isn't asked.
    assert!(ring.asked.lock().unwrap().is_empty());

    let mut ask = bring(&["github.com", "FIGMA.com"], "google-chrome", "Default");
    ask.wipe_after = Some(WipeAfter::Hour);
    let r = t.bring(&ask).await.unwrap();
    assert_eq!(r.import.app, "chrome");
    assert!(r.import.expires_at.is_some());
    assert_eq!(*ring.asked.lock().unwrap(), ["chrome"]);
    assert_eq!(
        r.skipped,
        ["1 cookie app-bound (v20), which only Google Chrome itself can read"]
    );
    let sent = spacesd.teleports();
    assert!(sent[0].expires_at_ms > 0);
    let cookies = cookies_of(&sent[0].bundle);
    let mut got: Vec<_> = cookies
        .iter()
        .map(|c| (c["name"].as_str().unwrap().to_owned(), decoded(c)))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("auth".to_owned(), "fig-secret".to_owned()),
            ("theme".to_owned(), "dark".to_owned()),
            ("user_session".to_owned(), "gh-secret".to_owned())
        ]
    );
    // Chrome's expiry goes as the double JavaScript reads it, written as JavaScript writes it.
    let text =
        String::from_utf8(tar_file(&sent[0].bundle, "cookies.json").unwrap().to_vec()).unwrap();
    assert!(
        text.contains(r#""expires_utc":13410000000000000,"#),
        "{text}"
    );
    let storage: Value =
        serde_json::from_slice(tar_file(&sent[0].bundle, "localstorage.json").unwrap()).unwrap();
    assert_eq!(
        storage,
        serde_json::json!([
            {"origin": "https://github.com", "key": "colour", "value": "blue"},
            {"origin": "https://figma.com", "key": "x", "value": "y"}
        ])
    );
    assert!(tar_file(&sent[0].bundle, "tabs.json").is_some());
}

#[tokio::test]
async fn a_wrong_v11_key_is_counted_and_never_sent() {
    let home = tempfile::tempdir().unwrap();
    chrome_profile(home.path());
    let spacesd = FakeSpacesd::start().await;
    let t = teleport(
        home.path(),
        FakeSpaces::new(spacesd.port),
        keyring(vec![("chrome", "wrong")]),
    );
    let r = t
        .bring(&bring(&["figma.com"], "google-chrome", "Default"))
        .await
        .unwrap();
    assert_eq!(
        r.skipped,
        [
            "1 cookie couldn't be decrypted (Google Chrome's Safe Storage key isn't in the keyring, or doesn't fit)"
        ]
    );
    // Only its localStorage went.
    assert!(cookies_of(&spacesd.teleports()[0].bundle).is_empty());
}

#[tokio::test]
async fn refusals_say_why() {
    let home = tempfile::tempdir().unwrap();
    firefox_profile(home.path());
    let spacesd = FakeSpacesd::start().await;
    let spaces = FakeSpaces::new(spacesd.port);
    let t = teleport(home.path(), spaces.clone(), keyring(vec![]));
    let profile = "abcd.default-release";

    assert_eq!(
        is_invalid(t.sites("netscape", "x").await, "browser"),
        "no browser netscape"
    );
    assert_eq!(
        t.sites("firefox", "nope").await.unwrap_err(),
        Fail::Error(RpcError::NotFound {
            what: "browser profile".into(),
            id: "firefox/nope".into()
        })
    );
    assert_eq!(
        t.sites("google-chrome", "Default").await.unwrap_err(),
        Fail::Error(RpcError::NotFound {
            what: "browser profile".into(),
            id: "google-chrome/Default".into()
        })
    );
    let mut other = bring(&["example.com"], "firefox", profile);
    other.id = "zzz".into();
    assert_eq!(
        t.bring(&other).await.unwrap_err(),
        Fail::Error(no_space("zzz"))
    );
    assert_eq!(
        is_invalid(t.bring(&bring(&[" "], "firefox", profile)).await, "sites"),
        "pick at least one site"
    );

    // The Space's browser didn't close: nothing is sent.
    spaces.code.store(3, Ordering::Relaxed);
    assert_eq!(
        t.bring(&bring(&["example.com"], "firefox", profile)).await.unwrap_err(),
        Fail::Error(RpcError::Unavailable {
            what: "teleport".into(),
            reason: "The Space's browser didn't close, so its sign-ins weren't replaced. Close it in the Space and try again."
                .into()
        })
    );
    spaces.code.store(0, Ordering::Relaxed);

    spacesd.refuse("GetManifest", 7, "no teleports here");
    assert_eq!(
        t.bring(&bring(&["example.com"], "firefox", profile))
            .await
            .unwrap_err(),
        Fail::Error(RpcError::Unavailable {
            what: "teleport".into(),
            reason: "the Space's spacesd refused the teleport manifest (7: no teleports here)"
                .into()
        })
    );
    assert!(spacesd.teleports().is_empty());
    assert!(t.imports(SPACE).unwrap().is_empty());
}

#[tokio::test]
async fn removes_a_teleport_and_one_the_space_wiped_already() {
    let home = tempfile::tempdir().unwrap();
    firefox_profile(home.path());
    let spacesd = FakeSpacesd::start().await;
    let t = teleport(home.path(), FakeSpaces::new(spacesd.port), keyring(vec![]));
    let profile = "abcd.default-release";
    let a = t
        .bring(&bring(&["example.com"], "firefox", profile))
        .await
        .unwrap();
    let b = t
        .bring(&bring(&["localhost"], "firefox", profile))
        .await
        .unwrap();
    assert_eq!(t.imports(SPACE).unwrap().len(), 2);

    t.remove(&a.import.import_id).await.unwrap();
    assert_eq!(spacesd.wiped(), std::slice::from_ref(&a.import.import_id));
    // Removed already: the board doesn't have it any more.
    assert_eq!(
        t.remove(&a.import.import_id).await.unwrap_err(),
        Fail::Error(RpcError::NotFound {
            what: "teleport".into(),
            id: a.import.import_id.clone()
        })
    );
    // The Space wiped it itself (NOT_FOUND): still a removal.
    spacesd
        .state
        .lock()
        .unwrap()
        .wiped
        .push(b.import.import_id.clone());
    t.remove(&b.import.import_id).await.unwrap();
    assert!(t.imports(SPACE).unwrap().is_empty());
}

#[tokio::test]
async fn a_remove_the_space_refuses_is_kept() {
    let home = tempfile::tempdir().unwrap();
    firefox_profile(home.path());
    let spacesd = FakeSpacesd::start().await;
    let t = teleport(home.path(), FakeSpaces::new(spacesd.port), keyring(vec![]));
    let a = t
        .bring(&bring(&["example.com"], "firefox", "abcd.default-release"))
        .await
        .unwrap();
    spacesd.refuse("WipeImport", 13, "disk full");
    assert_eq!(
        t.remove(&a.import.import_id).await.unwrap_err(),
        Fail::Error(RpcError::Unavailable {
            what: "teleport".into(),
            reason: "the Space's spacesd couldn't remove the sign-ins (13: disk full)".into()
        })
    );
    assert_eq!(t.imports(SPACE).unwrap().len(), 1);
}
