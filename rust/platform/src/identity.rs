//! This host's identity (apps/server/src/platform/Identity.ts): the data folder's `host_id`, `auth_token` and
//! `hub_token` files, read or made by `huntaway-store`, and the host's name.

use huntaway_store::datadir::DataDir;
use huntaway_store::datadir::identity as files;
use subtle::ConstantTimeEq;

use crate::StartupError;
use crate::config::ServerConfig;

#[derive(Debug, Clone)]
pub struct Identity {
    pub host_id: String,
    /// `--name`, else the machine's host name.
    pub host_name: String,
    /// The board token: `--token` if given, else the data folder's `auth_token`.
    pub token: String,
    /// Whether the token came from `--token` (then the ready line doesn't print it).
    pub token_given: bool,
    pub hub_token: String,
}

impl Identity {
    /// Reads or makes the files, in the TypeScript's order: `host_id`, `hub_token`, then `auth_token` unless a token is
    /// given.
    pub fn load(data: &DataDir, config: &ServerConfig) -> Result<Identity, StartupError> {
        let found = files::Identity::load(data, config.token.clone())?;
        Ok(Identity {
            host_id: found.host_id,
            host_name: files::host_name(config.name.as_deref()),
            token: found.token,
            token_given: found.token_given,
            hub_token: found.hub_token,
        })
    }

    /// Whether `given` is the board token, compared in constant time.
    pub fn is_board_token(&self, given: &str) -> bool {
        same_secret(given, &self.token)
    }

    pub fn is_hub_token(&self, given: &str) -> bool {
        same_secret(given, &self.hub_token)
    }

    /// The secret run `run_id` gives as the bearer token of its MCP servers.
    pub fn run_secret(&self, run_id: &str) -> String {
        files::run_secret(&self.token, run_id)
    }
}

/// Two secrets compared in constant time (their lengths aside).
pub fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn made_once_then_read() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::open(dir.path()).unwrap();
        let mut config = ServerConfig::test(dir.path());
        config.token = None;
        config.name = Some("box".into());
        let first = Identity::load(&data, &config).unwrap();
        assert_eq!(first.token.len(), 64);
        assert!(!first.token_given);
        assert_eq!(first.host_name, "box");
        let again = Identity::load(&data, &config).unwrap();
        assert_eq!(
            (&again.host_id, &again.token),
            (&first.host_id, &first.token)
        );
        assert!(again.is_board_token(&first.token));
        assert!(!again.is_board_token("x"));
        config.token = Some("given".into());
        let given = Identity::load(&data, &config).unwrap();
        assert!(given.token_given && given.is_board_token("given"));
    }
}
