//! This host's identity (apps/server/src/platform/Identity.ts): the data folder's `host_id`, `auth_token` and
//! `hub_token` files (one line each, 0600, made on first start as 64 hex characters), and its name.

use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use subtle::ConstantTimeEq;

use crate::config::Config;

#[derive(Debug, Clone)]
pub struct Identity {
    pub host_id: String,
    pub host_name: String,
    /// The board token: `--token` if given, else the data folder's `auth_token`.
    pub token: String,
    /// Whether the token came from `--token` (then the ready line doesn't print it).
    pub token_given: bool,
    pub hub_token: String,
}

impl Identity {
    pub fn load(config: &Config) -> Result<Identity, String> {
        let dir = &config.data_dir;
        let host_id = load_or_make(dir, "host_id")?;
        let hub_token = load_or_make(dir, "hub_token")?;
        let (token, token_given) = match &config.token {
            Some(t) => (t.clone(), true),
            None => (load_or_make(dir, "auth_token")?, false),
        };
        let host_name = config
            .name
            .clone()
            .or_else(|| {
                std::fs::read_to_string("/proc/sys/kernel/hostname")
                    .ok()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "host".into());
        Ok(Identity {
            host_id,
            host_name,
            token,
            token_given,
            hub_token,
        })
    }

    /// Whether `given` is the board token, compared in constant time.
    pub fn is_board_token(&self, given: &str) -> bool {
        same_secret(given, &self.token)
    }

    pub fn is_hub_token(&self, given: &str) -> bool {
        same_secret(given, &self.hub_token)
    }
}

/// Two secrets compared in constant time (their lengths aside).
pub fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

/// 64 hex characters, as the TS server makes them.
pub fn new_token() -> String {
    let bytes: [u8; 32] = rand::random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A one-line file's value, or a new token written to it (0600).
fn load_or_make(dir: &Path, name: &str) -> Result<String, String> {
    let file = dir.join(name);
    if let Ok(text) = std::fs::read_to_string(&file) {
        let value = text.trim();
        if !value.is_empty() {
            return Ok(value.to_owned());
        }
    }
    let value = new_token();
    let fail = |e: std::io::Error| format!("can't read or make {name}: {e}");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&file)
        .map_err(fail)?;
    f.write_all(format!("{value}\n").as_bytes()).map_err(fail)?;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).map_err(fail)?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_64_hex_characters() {
        let t = new_token();
        assert_eq!(t.len(), 64);
        assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(same_secret(&t, &t.clone()));
        assert!(!same_secret(&t, "x"));
    }
}
