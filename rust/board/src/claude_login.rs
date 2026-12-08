//! A Claude Code config's login, wherever Claude Code keeps it (apps/server/src/profiles/claudeLogin.ts, HE-87). On
//! Linux that is `.credentials.json` in its folder. On macOS it is the login keychain, and the file is only where
//! Claude Code looks when the keychain has none, and which it deletes once it has saved the login in the keychain.
//!
//! Claude Code names its keychain item after the config folder (as Claude Code 2.1 does, in its `secureStorage`):
//! `Claude Code-credentials` with no `CLAUDE_CONFIG_DIR`, else that followed by `-` and the first 8 hex digits of the
//! folder's sha256. A board config with a folder runs its agents with it as `CLAUDE_CONFIG_DIR`; a plain `claude` in a
//! terminal runs with none, in `~/.claude`. So a config whose folder is `~/.claude` has two items: its agents' and the
//! terminal's, and a login copied into it goes in both. The keychain is `security` (`$HUNTAWAY_SECURITY`), so tests
//! give a fake.

use std::process::Stdio;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::projects::expand_tilde;

const SERVICE: &str = "Claude Code-credentials";

/// What Claude Code calls its keychain items' account: the user's name when it's a plain one.
fn keychain_account(user: &str) -> String {
    if !user.is_empty()
        && user
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        user.to_owned()
    } else {
        "claude-code-user".to_owned()
    }
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

/// Whether `s` is a JSON object, as a login is.
fn is_login(s: &str) -> bool {
    huntaway_protocol::json_text::from_str::<serde_json::Value>(s).is_ok_and(|v| v.is_object())
}

/// `path.join(home, ".claude")`.
fn home_claude(home: &str) -> String {
    format!("{}/.claude", home.trim_end_matches('/'))
}

/// Reading and saving Claude configs' logins on this host (`makeClaudeLogins`).
#[derive(Debug, Clone)]
pub struct ClaudeLogins {
    /// The host is a Mac (`ServerConfig.platform` `mac-…`): logins are in the keychain.
    pub mac: bool,
    account: String,
    home: String,
    security: String,
}

/// One config's login.
#[derive(Debug, Clone)]
pub struct ClaudeLogin<'a> {
    logins: &'a ClaudeLogins,
    config_dir: String,
    /// The file Claude Code keeps the login in where there's no keychain, and reads when the keychain has none.
    pub file: String,
}

impl ClaudeLogins {
    /// For `platform` (`linux-x64`, `mac-arm64`…), the user's name, the home folder and `security`'s path.
    pub fn new(platform: &str, user: &str, home: &str, security: &str) -> ClaudeLogins {
        ClaudeLogins {
            mac: platform.starts_with("mac-"),
            account: keychain_account(user),
            home: home.to_owned(),
            security: security.to_owned(),
        }
    }

    /// The login of the config whose folder is `config_dir` (`''` for `~/.claude`).
    pub fn of(&self, config_dir: &str) -> ClaudeLogin<'_> {
        let given = if config_dir.trim().is_empty() {
            "~/.claude"
        } else {
            config_dir
        };
        let dir = expand_tilde(given, &self.home);
        ClaudeLogin {
            logins: self,
            config_dir: config_dir.to_owned(),
            file: format!("{}/.credentials.json", dir.trim_end_matches('/')),
        }
    }

    /// `security` with `args`, fed `input`: its exit code and stdout. 30 s at most.
    async fn security(&self, args: &[&str], input: &str) -> Result<(i32, String), String> {
        let run = async {
            let mut child = tokio::process::Command::new(&self.security)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| format!("security: {e}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(input.as_bytes()).await;
            }
            let out = child
                .wait_with_output()
                .await
                .map_err(|e| format!("security: {e}"))?;
            Ok((
                out.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&out.stdout).into_owned(),
            ))
        };
        tokio::time::timeout(Duration::from_secs(30), run)
            .await
            .unwrap_or_else(|_| Err("security took more than 30 seconds".into()))
    }

    /// The keychain items a config's login is read from, its agents' first.
    fn services(&self, config_dir: &str) -> Vec<String> {
        let given = config_dir.trim();
        if given.is_empty() {
            return vec![SERVICE.to_owned()];
        }
        let dir = expand_tilde(given, &self.home);
        // NFC, as the TypeScript normalizes it: folders here are what a user typed, so already NFC in practice.
        let sum = Sha256::digest(dir.as_bytes());
        let own = format!("{SERVICE}-{}", &hex_bytes(&sum)[..8]);
        if dir.trim_end_matches('/') == home_claude(&self.home) {
            vec![own, SERVICE.to_owned()]
        } else {
            vec![own]
        }
    }

    async fn read_keychain(&self, service: &str) -> Option<String> {
        match self
            .security(
                &[
                    "find-generic-password",
                    "-a",
                    &self.account,
                    "-w",
                    "-s",
                    service,
                ],
                "",
            )
            .await
        {
            Ok((code, stdout)) => {
                let out = stdout.trim();
                (code == 0 && is_login(out)).then(|| out.to_owned())
            }
            Err(reason) => {
                tracing::warn!(
                    module = "profiles",
                    "reading a Claude login from the keychain: {reason}"
                );
                None
            }
        }
    }
}

fn hex_bytes(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

impl ClaudeLogin<'_> {
    /// The login (`.credentials.json`'s JSON), from the keychain first on macOS; None when there's none.
    pub async fn read(&self) -> Option<String> {
        if self.logins.mac {
            for service in self.logins.services(&self.config_dir) {
                if let Some(found) = self.logins.read_keychain(&service).await {
                    return Some(found);
                }
            }
        }
        huntaway_platform::files::read_text(&self.file).ok()
    }

    /// Saves `json` as the login in each keychain item the config's agents and a terminal's `claude` read (macOS
    /// only). In hex as Claude Code writes it, through `security -i`'s input so the login is in no process's arguments
    /// (unless the line is too long for it). `security -i` can exit 0 when a command in it failed: the item read back
    /// is what says it's saved.
    pub async fn save_in_keychain(&self, json: &str) -> Result<(), String> {
        let l = self.logins;
        for service in l.services(&self.config_dir) {
            let line = format!(
                "add-generic-password -U -a \"{}\" -s \"{service}\" -X \"{}\"\n",
                l.account,
                hex(json)
            );
            if line.encode_utf16().count() < 4000 {
                l.security(&["-i"], &line).await?;
            } else {
                l.security(
                    &[
                        "add-generic-password",
                        "-U",
                        "-a",
                        &l.account,
                        "-s",
                        &service,
                        "-X",
                        &hex(json),
                    ],
                    "",
                )
                .await?;
            }
            if l.read_keychain(&service).await.as_deref() != Some(json.trim()) {
                return Err(format!(
                    "couldn't save the login in the macOS keychain as \"{service}\" (is the keychain locked?)"
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_keychain_items_as_claude_code_does() {
        let l = ClaudeLogins::new("mac-arm64", "ivy", "/Users/ivy", "security");
        assert_eq!(l.services(""), [SERVICE]);
        let dir = "/Users/ivy/work";
        let sum = hex_bytes(&Sha256::digest(dir.as_bytes()));
        assert_eq!(l.services("~/work"), [format!("{SERVICE}-{}", &sum[..8])]);
        let both = l.services("~/.claude/");
        assert_eq!(both.len(), 2);
        assert_eq!(both[1], SERVICE);
        assert_eq!(keychain_account("ivy.m"), "ivy.m");
        assert_eq!(keychain_account("Ivy M"), "claude-code-user");
        assert_eq!(l.of("").file, "/Users/ivy/.claude/.credentials.json");
    }
}
