//! A browser's cookies, read from a copy of its database, and those Chromium encrypts opened with the key it keeps in the
//! user's keyring.

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use aes::Aes128;
use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockDecryptMut, KeyIvInit};
use rusqlite::{Connection, OpenFlags};
use sha2::Digest;

use super::browsers::Browser;
use super::bundle::Cookie;
use crate::contract::types::BrowserKind;
use crate::platform::proc::proc;
use crate::platform::text::random_hex;

/// A cookie as the browser keeps it.
#[derive(Clone, Debug)]
pub struct Raw {
    pub host: String,
    pub name: String,
    encrypted: Vec<u8>,
    value: String,
    path: String,
    expires: i64,
    is_secure: bool,
    is_httponly: bool,
    samesite: i64,
}
/// What there is of them, and the version of the database they are in.
#[derive(Clone, Debug, Default)]
pub struct Read {
    pub all: Vec<Raw>,
    version: i64,
}

/// The copies, gone once they were read.
struct Copy(PathBuf);
impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Reads them. The browser may have the database open, so it is a copy that is.
pub fn read(kind: BrowserKind, dir: &Path) -> Read {
    let file = match kind {
        BrowserKind::Firefox => dir.join("cookies.sqlite"),
        BrowserKind::Chromium => {
            let changed = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
            let (old, new) = (dir.join("Cookies"), dir.join("Network/Cookies"));
            if changed(&new) > changed(&old) { new } else { old }
        }
    };
    let copy = Copy(std::env::temp_dir().join(format!("huntaway-cookies-{}", random_hex(8))));
    let read = || -> Option<Read> {
        std::fs::DirBuilder::new().mode(0o700).create(&copy.0).ok()?;
        let to = copy.0.join("db.sqlite");
        std::fs::copy(&file, &to).ok()?;
        for more in ["-wal", "-shm"] {
            let of = |p: &Path| format!("{}{more}", p.display());
            let _ = std::fs::copy(of(&file), of(&to));
        }
        let db = Connection::open_with_flags(&to, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
        rows(kind, &db).ok()
    };
    if file.exists() { read().unwrap_or_default() } else { Read::default() }
}
fn rows(kind: BrowserKind, db: &Connection) -> rusqlite::Result<Read> {
    // Those of a page within another are theirs only there, so they aren't a sign-in to take elsewhere.
    let sql = match kind {
        BrowserKind::Firefox => {
            "SELECT host, name, CAST('' AS BLOB), value, path, expiry, isSecure, isHttpOnly, sameSite FROM moz_cookies WHERE originAttributes = ''".to_owned()
        }
        BrowserKind::Chromium => {
            let parted: i64 = db.query_row("SELECT count(*) FROM pragma_table_info('cookies') WHERE name = 'top_frame_site_key'", [], |r| r.get(0))?;
            let own = if parted == 1 { " WHERE top_frame_site_key = ''" } else { "" };
            format!("SELECT host_key, name, encrypted_value, CAST(value AS TEXT), path, expires_utc, is_secure, is_httponly, samesite FROM cookies{own}")
        }
    };
    let version = match kind {
        BrowserKind::Firefox => db.query_row("SELECT CAST(user_version AS TEXT) FROM pragma_user_version", [], |r| r.get::<_, String>(0)),
        BrowserKind::Chromium => db.query_row("SELECT CAST(value AS TEXT) FROM meta WHERE key = 'version'", [], |r| r.get(0)),
    };
    let mut statement = db.prepare(&sql)?;
    let all = statement.query_map([], |r| {
        Ok(Raw {
            host: r.get(0)?,
            name: r.get(1)?,
            encrypted: r.get(2)?,
            value: r.get(3)?,
            path: r.get(4)?,
            expires: r.get(5)?,
            is_secure: r.get(6)?,
            is_httponly: r.get(7)?,
            samesite: r.get(8)?,
        })
    })?;
    Ok(Read { all: all.collect::<Result<_, _>>()?, version: version.ok().and_then(|v| v.parse().ok()).unwrap_or(0) })
}

/// Between 1601, which Chromium counts from, and 1970.
const CHROME_EPOCH: i64 = 11_644_473_600 * 1_000_000;
/// The version of Firefox's database since which it counts in milliseconds.
const FIREFOX_MS: i64 = 16;
/// The version of Chromium's since which a value starts with a hash of its host.
const WITH_HASH: i64 = 24;

type Key = [u8; 16];
fn key(secret: &[u8]) -> Key {
    let mut key = Key::default();
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(secret, b"saltysalt", 1, &mut key);
    key
}
/// A value opened, where the key fits it.
fn open(key: &Key, host: &str, body: &[u8], with_hash: bool) -> Option<Vec<u8>> {
    if body.is_empty() || !body.len().is_multiple_of(16) {
        return None;
    }
    let mut body = body.to_vec();
    let open = cbc::Decryptor::<Aes128>::new(key.into(), &[b' '; 16].into());
    let plain = open.decrypt_padded_mut::<Pkcs7>(&mut body).ok()?;
    match plain.strip_prefix(&sha2::Sha256::digest(host)[..]) {
        Some(value) => Some(value.to_vec()),
        None if with_hash => None,
        None => Some(plain.to_vec()),
    }
}
/// The key a browser has in the keyring, by the name it has it under.
async fn from_keyring(name: &str) -> Option<Key> {
    let said = proc("secret-tool").args(["lookup", "application", name]).run().await.ok().filter(|r| r.ok())?;
    let secret = said.stdout.trim_end_matches(['\r', '\n']);
    (!secret.is_empty()).then(|| key(secret.as_bytes()))
}

/// Cookies that can be sent, and how many couldn't be read.
#[derive(Default)]
pub struct Opened {
    pub cookies: Vec<Cookie>,
    /// Which only the browser itself can open.
    pub app_bound: usize,
    pub unread: usize,
}
fn cookie(c: &Raw, value: Vec<u8>, expires_utc: i64) -> Cookie {
    Cookie {
        host: c.host.clone(),
        name: c.name.clone(),
        value,
        path: c.path.clone(),
        expires_utc,
        is_secure: c.is_secure,
        is_httponly: c.is_httponly,
        samesite: if (0..=2).contains(&c.samesite) { c.samesite } else { -1 },
    }
}
pub async fn opened(browser: &Browser, read: &Read, wanted: impl Fn(&str) -> bool) -> Opened {
    let mut out = Opened::default();
    let mut kept: Option<Option<Key>> = None;
    for c in read.all.iter().filter(|c| wanted(&c.host)) {
        if browser.kind == BrowserKind::Firefox {
            let expires = match c.expires {
                0 => 0,
                n if read.version >= FIREFOX_MS => n.saturating_mul(1000).saturating_add(CHROME_EPOCH),
                n => n.saturating_mul(1_000_000).saturating_add(CHROME_EPOCH),
            };
            out.cookies.push(cookie(c, c.value.clone().into_bytes(), expires));
            continue;
        }
        let Some((version, body)) = c.encrypted.split_first_chunk::<3>().filter(|(v, _)| v[0] == b'v' && v[1..].iter().all(u8::is_ascii_digit)) else {
            if !c.encrypted.is_empty() {
                out.unread += 1;
            } else if !c.value.is_empty() {
                out.cookies.push(cookie(c, c.value.clone().into_bytes(), c.expires));
            }
            continue;
        };
        let key = match version {
            b"v20" => {
                out.app_bound += 1;
                continue;
            }
            b"v10" => Some(key(b"peanuts")),
            _ => match kept {
                Some(kept) => kept,
                None => *kept.insert(match browser.keyring {
                    Some(name) => from_keyring(name).await,
                    None => None,
                }),
            },
        };
        match key.and_then(|k| open(&k, &c.host, body, read.version >= WITH_HASH)) {
            Some(value) => out.cookies.push(cookie(c, value, c.expires)),
            None => out.unread += 1,
        }
    }
    out
}

/// Encrypts as Chromium does without a keyring, for a test's profile.
#[cfg(test)]
pub fn sealed(host: Option<&str>, value: &str) -> Vec<u8> {
    use aes::cipher::BlockEncryptMut;
    let mut plain = host.map(|h| sha2::Sha256::digest(h).to_vec()).unwrap_or_default();
    plain.extend(value.as_bytes());
    let size = plain.len();
    plain.resize(size + 16, 0);
    let seal = cbc::Encryptor::<Aes128>::new(&key(b"peanuts").into(), &[b' '; 16].into());
    let body = seal.encrypt_padded_mut::<Pkcs7>(&mut plain, size).expect("room for its padding");
    [b"v10", body].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_opens_only_as_what_it_is() {
        let k = key(b"peanuts");
        let plain = sealed(None, "session=abc123");
        assert_eq!(open(&k, "github.com", &plain[3..], false).as_deref(), Some(&b"session=abc123"[..]));
        assert_eq!(open(&k, "github.com", &plain[3..], true), None);
        let hashed = sealed(Some("github.com"), "v");
        assert_eq!(open(&k, "github.com", &hashed[3..], true).as_deref(), Some(&b"v"[..]));
        assert_eq!((open(&k, "x.com", &hashed[3..], true), open(&k, "x.com", &[1, 2, 3], false)), (None, None));
    }
}
