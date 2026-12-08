//! This host's identity (apps/server/src/platform/Identity.ts): `host_id`, `auth_token` and `hub_token` at the top of
//! the data folder, each 64 lowercase hex characters and a newline, 0600, made on first start. A file that is missing,
//! empty or only whitespace is made again; its value is read trimmed.
//!
//! A run's MCP secret is derived from the board token, never stored: `HMAC-SHA256(token, "mcp:" + run id)` in hex.

use hmac::{Hmac, Mac};
use sha2::Sha256;

use super::{DataDir, read_text, write_private};
use crate::{Error, Result};

/// 64 hex characters from 32 random bytes (`newToken`).
pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    // The OS's random source failing is not something to go on from.
    getrandom::fill(&mut bytes).expect("the OS's random source");
    hex(&bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads a one-line file of the data folder, or makes it with a new token (`loadOrMake`). Fails with the TypeScript's
/// StartupError reason.
pub fn load_or_make(data: &DataDir, name: &str) -> Result<String> {
    let file = data.file(name);
    let failed = |e: std::io::Error| Error::Startup(format!("can't read or make {name}: {e}"));
    match std::fs::read(&file) {
        Ok(bytes) => {
            let text = crate::json_text::text_of(&bytes);
            let value = text.trim();
            if !value.is_empty() {
                return Ok(value.to_owned());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        // Not made again over one that is there: the host would be another to its hubs and links. (The TypeScript does.)
        Err(e) => return Err(failed(e)),
    }
    let value = new_token();
    write_private(&file, format!("{value}\n").as_bytes(), 0o600).map_err(failed)?;
    Ok(value)
}

/// The host's identity files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub host_id: String,
    /// The board token: `--token` if given (then no `auth_token` file is made), else the file's.
    pub token: String,
    /// Whether the token came from `--token`.
    pub token_given: bool,
    /// The token other hosts use to dial in.
    pub hub_token: String,
}

impl Identity {
    /// Loads or makes the files, in the TypeScript's order: `host_id`, `hub_token`, then `auth_token` unless `token` is
    /// given.
    pub fn load(data: &DataDir, token: Option<String>) -> Result<Self> {
        let host_id = load_or_make(data, "host_id")?;
        let hub_token = load_or_make(data, "hub_token")?;
        let token_given = token.is_some();
        let token = match token {
            Some(t) => t,
            None => load_or_make(data, "auth_token")?,
        };
        Ok(Identity {
            host_id,
            token,
            token_given,
            hub_token,
        })
    }

    /// The secret run `run_id` gives as the bearer token of its MCP servers.
    pub fn run_secret(&self, run_id: &str) -> String {
        run_secret(&self.token, run_id)
    }

    /// Whether `given` is run `run_id`'s secret, compared in constant time.
    pub fn is_run_secret(&self, run_id: &str, given: &str) -> bool {
        let want = self.run_secret(run_id);
        want.len() == given.len()
            && want
                .bytes()
                .zip(given.bytes())
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                == 0
    }
}

/// `HMAC-SHA256(token, "mcp:" + run id)`, lowercase hex.
pub fn run_secret(token: &str, run_id: &str) -> String {
    // HMAC takes a key of any length.
    let mut mac = Hmac::<Sha256>::new_from_slice(token.as_bytes()).expect("any key length");
    mac.update(format!("mcp:{run_id}").as_bytes());
    hex(&mac.finalize().into_bytes())
}

/// The host's name: `name` if given, else `/proc/sys/kernel/hostname` trimmed, else `host`.
pub fn host_name(name: Option<&str>) -> String {
    let found = match name {
        Some(n) => n.to_owned(),
        None => read_text(std::path::Path::new("/proc/sys/kernel/hostname"))
            .map(|t| t.trim().to_owned())
            .unwrap_or_default(),
    };
    if found.is_empty() {
        "host".into()
    } else {
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn files_are_made_once_as_the_typescript_makes_them() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::at(dir.path());
        let first = Identity::load(&data, None).unwrap();
        for name in ["host_id", "hub_token", "auth_token"] {
            let text = std::fs::read_to_string(data.file(name)).unwrap();
            assert_eq!(text.len(), 65);
            assert!(text.ends_with('\n'));
            assert!(
                text[..64]
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
            assert_eq!(
                std::fs::metadata(data.file(name))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        assert_eq!(Identity::load(&data, None).unwrap(), first);
        // A file left empty is made again; one with spaces around its value is read trimmed.
        std::fs::write(data.file("hub_token"), "  \n").unwrap();
        std::fs::write(data.file("host_id"), "  abc \n").unwrap();
        let again = Identity::load(&data, None).unwrap();
        assert_eq!(again.host_id, "abc");
        assert_ne!(again.hub_token, first.hub_token);
    }

    #[test]
    fn a_file_that_is_there_is_never_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::at(dir.path());
        // Written, not read: only its owner's write bit. (Root reads it all the same.)
        let file = data.file("host_id");
        std::fs::write(&file, "mine\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o200)).unwrap();
        match load_or_make(&data, "host_id") {
            Ok(v) => assert_eq!(v, "mine"),
            Err(e) => assert!(e.to_string().contains("can't read or make host_id"), "{e}"),
        }
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine\n");
        std::fs::write(&file, b"caf\xe9\n").unwrap();
        assert_eq!(load_or_make(&data, "host_id").unwrap(), "caf\u{fffd}");
    }

    #[test]
    fn a_given_token_makes_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::at(dir.path());
        let id = Identity::load(&data, Some("given".into())).unwrap();
        assert!(id.token_given);
        assert!(!data.file("auth_token").exists());
    }

    #[test]
    fn run_secrets_are_hmac_sha256_of_the_token() {
        // RFC 4231 test case 2: key "Jefe", data "what do ya want for nothing?".
        let mut mac = Hmac::<Sha256>::new_from_slice(b"Jefe").unwrap();
        mac.update(b"what do ya want for nothing?");
        assert_eq!(
            hex(&mac.finalize().into_bytes()),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        let id = Identity {
            host_id: "h".into(),
            token: "t".into(),
            token_given: true,
            hub_token: "u".into(),
        };
        let secret = id.run_secret("r1");
        assert_eq!(secret, run_secret("t", "r1"));
        assert_eq!(secret.len(), 64);
        assert!(id.is_run_secret("r1", &secret));
        assert!(!id.is_run_secret("r2", &secret));
    }
}
