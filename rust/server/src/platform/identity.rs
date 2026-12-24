//! Who this host is: its id, its name, and the secrets that let others in.

use hmac::{Hmac, Mac};

use super::config::Config;
use super::data_dir::{DataDir, write_private};
use super::text;

#[derive(Debug)]
pub struct Identity {
    pub host_id: String,
    pub host_name: String,
    /// The board's token: whoever has it is the board's owner.
    pub token: String,
    /// It was given at the start, so it isn't told again.
    pub token_given: bool,
    /// What another host needs to link this one.
    pub hub_token: String,
}

impl Identity {
    pub fn open(config: &Config, dir: &DataDir) -> Result<Self, String> {
        let load = |name: &str| {
            let file = dir.file(name);
            match std::fs::read_to_string(&file).ok().and_then(|t| text::some(&t)) {
                Some(value) => Ok(value),
                None => {
                    let value = text::random_hex(32);
                    write_private(&file, format!("{value}\n")).map(|()| value).map_err(|e| format!("can't read or make {name}: {e}"))
                }
            }
        };
        let name = config.name.clone().or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok()).unwrap_or_default();
        Ok(Self {
            host_id: load("host_id")?,
            hub_token: load("hub_token")?,
            token: match &config.token {
                Some(token) => token.clone(),
                None => load("auth_token")?,
            },
            token_given: config.token.is_some(),
            host_name: text::some(&name).unwrap_or_else(|| "host".into()),
        })
    }

    /// What a run's agent signs in to the board's MCP servers with: made from the token, so it is kept nowhere.
    pub fn run_secret(&self, run: &str) -> String {
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(self.token.as_bytes()).expect("a key of any length");
        mac.update(format!("mcp:{run}").as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }

    pub fn is_run_secret(&self, run: &str, given: &str) -> bool {
        text::same_secret(&self.run_secret(run), given)
    }
}
