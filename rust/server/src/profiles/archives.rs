//! A config's login and settings as one archive, to copy them to another config, often another host's.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value};

use super::{configs, login};
use crate::app::Inner;
use crate::contract::types::{Agent, AgentConfig, ConfigArchive, ConfigsImportArchiveAnswer, ConflictReason};
use crate::error::{Res, conflict, invalid, not_found, unavailable};
use crate::platform::config::expand;
use crate::platform::json;
use crate::platform::proc::proc;
use crate::platform::text::{secs, some, uuid};

const CREDENTIALS: &str = ".credentials.json";
const CLAUDE_JSON: &str = ".claude.json";
/// What a call takes, less the JSON around it.
const MOST: usize = 12 * 1024 * 1024 - 64 * 1024;

/// What of a config's folder is copied, and which of it is its login.
struct Files {
    dir: String,
    entries: &'static [&'static str],
    login: &'static str,
}
fn files(config: &AgentConfig, home: &str) -> Files {
    let (usual, entries, login): (_, &[&str], _) = match config.agent {
        Agent::Codex => ("~/.codex", &["auth.json", "config.toml", "AGENTS.md", "skills", "rules", "prompts"], "auth.json"),
        Agent::Acp => (
            "~/.gemini",
            &["antigravity-acp/acp_token.json", "antigravity-acp/settings.json", "settings.json", "GEMINI.md", "config"],
            "antigravity-acp/acp_token.json",
        ),
        Agent::Claude => (
            "~/.claude",
            &[
                CREDENTIALS,
                CLAUDE_JSON,
                "settings.json",
                "settings.local.json",
                "CLAUDE.md",
                "keybindings.json",
                "agents",
                "commands",
                "skills",
                "plugins",
                "hooks",
                "output-styles",
            ],
            CREDENTIALS,
        ),
    };
    Files { dir: expand(&some(&config.config_dir).unwrap_or_else(|| usual.into()), home), entries, login }
}
/// Whether it is the config a `claude` in a terminal has, which keeps its account in the home folder.
fn is_terminal(config: &AgentConfig, dir: &str, home: &str) -> bool {
    config.agent == Agent::Claude && dir.trim_end_matches('/') == format!("{home}/.claude")
}
fn need(app: &Inner, id: &str) -> Res<AgentConfig> {
    app.read(|t| configs::get(t, id))?.ok_or_else(|| not_found("agent config", id))
}
fn no_tar(why: impl ToString) -> crate::error::Error {
    unavailable("tar", why.to_string())
}

/// A folder with a login in it, for as long as it takes to pack.
struct Staged(String);
impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn write_secret(path: &str, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?.write_all(text.as_bytes())
}

pub async fn export(app: &Inner, id: &str) -> Res<ConfigArchive> {
    let (config, home) = (need(app, id)?, &app.config.home);
    let of = files(&config, home);
    let is_there = |e: &&&str| Path::new(&of.dir).join(e).exists();
    let mut staged: Vec<(&str, String)> = vec![];
    if config.agent == Agent::Claude {
        staged.extend(login::read(app, &config.config_dir).await.map(|login| (CREDENTIALS, login)));
        if is_terminal(&config, &of.dir, home) && !is_there(&&CLAUDE_JSON) {
            staged.extend(fs::read_to_string(format!("{home}/{CLAUDE_JSON}")).ok().map(|own| (CLAUDE_JSON, own)));
        }
    }
    let is_staged = |e: &str| staged.iter().any(|(name, _)| *name == e);
    let packed: Vec<&str> = of.entries.iter().filter(|e| !is_staged(e)).filter(is_there).copied().collect();
    if packed.is_empty() && staged.is_empty() {
        return Err(invalid("config_dir", format!("nothing to copy in {}", of.dir)));
    }
    let mut tar = proc("tar").args(["czf", "-"]).limit(secs(600));
    let mut _held = None;
    if !staged.is_empty() {
        let dir = format!("{}/huntaway-login-{}", std::env::temp_dir().display(), uuid());
        fs::create_dir(&dir).and_then(|()| fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))).map_err(no_tar)?;
        _held = Some(Staged(dir.clone()));
        for (name, text) in &staged {
            write_secret(&format!("{dir}/{name}"), text).map_err(no_tar)?;
        }
        tar = tar.args(["-C", &dir]).args(staged.iter().map(|(name, _)| *name));
    }
    if !packed.is_empty() {
        tar = tar.args(["-C", &of.dir]).args(packed.iter().copied());
    }
    let (code, (bytes, more), stderr) = tar.bytes(MOST).await.map_err(no_tar)?;
    if code != 0 {
        return Err(invalid("config_dir", format!("tar failed: {}", stderr.trim())));
    }
    if more {
        let most = MOST / 1024 / 1024;
        return Err(invalid("config_dir", format!("{} packs to more than {most} MiB, more than a host takes in one call", of.dir)));
    }
    let names = of.entries.iter().filter(|e| is_staged(e) || packed.contains(e)).map(|e| (*e).to_owned()).collect();
    Ok(ConfigArchive { archive: STANDARD.encode(&bytes), files: names, bytes: i64::try_from(bytes.len()).unwrap_or(i64::MAX) })
}

fn object(path: &str) -> Option<Map<String, Value>> {
    json::from_str(&fs::read_to_string(path).ok()?).ok()
}
/// Tells a terminal's `claude` whose login it has now.
fn tell_terminal(dir: &str, home: &str) -> std::io::Result<()> {
    let Some(copied) = object(&format!("{dir}/{CLAUDE_JSON}")) else { return Ok(()) };
    let file = format!("{home}/{CLAUDE_JSON}");
    let mut own = object(&file).unwrap_or_default();
    for key in ["oauthAccount", "hasCompletedOnboarding"] {
        if let Some(value) = copied.get(key) {
            own.insert(key.into(), value.clone());
        }
    }
    let next = format!("{file}.huntaway-copy");
    write_secret(&next, &Value::Object(own).to_string())?;
    fs::rename(next, file)
}

pub async fn import(app: &Inner, id: &str, archive: &str, overwrite: bool) -> Res<ConfigsImportArchiveAnswer> {
    let (config, home) = (need(app, id)?, &app.config.home);
    let of = files(&config, home);
    let is_claude = config.agent == Agent::Claude;
    let has_login = if is_claude { login::read(app, &config.config_dir).await.is_some() } else { Path::new(&of.dir).join(of.login).exists() };
    if !overwrite && has_login {
        return Err(conflict(ConflictReason::InUse, format!("{} already has a login; choose overwrite to replace it", of.dir)));
    }
    let bytes = STANDARD.decode(archive.trim()).map_err(|e| invalid("archive", format!("bad archive: {e}")))?;
    fs::create_dir_all(&of.dir).map_err(no_tar)?;
    let _ = fs::set_permissions(&of.dir, fs::Permissions::from_mode(0o700));
    let tar = async |args: &[&str]| {
        let out = proc("tar").args(args.iter().copied()).stdin(bytes.clone()).limit(secs(600)).run().await.map_err(no_tar)?;
        if out.ok() { Ok(out.stdout) } else { Err(invalid("archive", format!("tar failed: {}", out.stderr.trim()))) }
    };
    let list = tar(&["tzf", "-"]).await?;
    let has = |name: &str| list.lines().any(|l| l.trim_start_matches("./").trim_end_matches('/') == name);
    tar(&["xzf", "-", "-C", &of.dir]).await?;
    if is_claude && login::on_mac(app) && has(CREDENTIALS) {
        let file = login::file(app, &config.config_dir);
        let copied = fs::read_to_string(&file).map_err(no_tar)?;
        login::save_in_keychain(app, &config.config_dir, &copied).await.map_err(|e| no_tar(e.text()))?;
        let _ = fs::remove_file(file);
    }
    if is_terminal(&config, &of.dir, home) && has(CLAUDE_JSON) {
        tell_terminal(&of.dir, home).map_err(|e| no_tar(format!("~/.claude.json: {e}")))?;
    }
    Ok(ConfigsImportArchiveAnswer { dir: of.dir })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::types::NewAgentConfig;
    use crate::testing::{Board, board, board_with, script};

    fn write(path: &str, text: &str) {
        fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn read(path: &str) -> String {
        fs::read_to_string(path).unwrap_or_default()
    }
    fn config(board: &Board, name: &str, dir: &str, agent: Agent) -> String {
        configs::create(board, &NewAgentConfig { name: name.into(), config_dir: Some(dir.into()), agent: Some(agent), ..Default::default() }).unwrap().id
    }

    #[tokio::test]
    async fn a_login_and_its_settings_are_copied_and_nothing_else() {
        let board = board().await;
        let dir = &board.config.home;
        for (file, text) in [
            (CREDENTIALS, "{}"),
            ("settings.json", "{}"),
            ("skills/s/SKILL.md", "skill"),
            ("history.jsonl", "secret history"),
            ("projects/p/session.jsonl", "a conversation"),
        ] {
            write(&format!("{dir}/from/{file}"), text);
        }
        let to = format!("{dir}/to/nested");
        let (a, b) = (config(&board, "a", &format!("{dir}/from"), Agent::Claude), config(&board, "b", &to, Agent::Claude));
        let out = export(&board, &a).await.unwrap();
        assert_eq!(out.files, [CREDENTIALS, "settings.json", "skills"]);
        assert_eq!(import(&board, &b, &out.archive, false).await.unwrap().dir, to);
        assert_eq!(read(&format!("{to}/skills/s/SKILL.md")), "skill");
        assert!(!Path::new(&format!("{to}/history.jsonl")).exists() && !Path::new(&format!("{to}/projects")).exists());
        assert_eq!(fs::metadata(&to).unwrap().permissions().mode() & 0o777, 0o700);
        let refused = import(&board, &b, &out.archive, false).await.unwrap_err();
        assert!(refused.text().contains("already has a login"));
        import(&board, &b, &out.archive, true).await.unwrap();
        for bad in ["not base64!", "aGVsbG8="] {
            assert_eq!(import(&board, &b, bad, true).await.unwrap_err().wire().unwrap()["_tag"], "Invalid");
        }
        let empty = config(&board, "c", &format!("{dir}/empty"), Agent::Claude);
        assert!(export(&board, &empty).await.unwrap_err().text().contains("nothing to copy"));

        write(&format!("{dir}/codex/auth.json"), "{}");
        write(&format!("{dir}/codex/settings.json"), "{}");
        let codex = config(&board, "x", &format!("{dir}/codex"), Agent::Codex);
        assert_eq!(export(&board, &codex).await.unwrap().files, ["auth.json"]);
        write(&format!("{dir}/gemini/antigravity-acp/acp_token.json"), "{}");
        write(&format!("{dir}/gemini/antigravity-acp/tmp/x"), "{}");
        let acp = config(&board, "g", &format!("{dir}/gemini"), Agent::Acp);
        assert_eq!(export(&board, &acp).await.unwrap().files, ["antigravity-acp/acp_token.json"]);

        let mut noise = vec![0u8; MOST + 1024 * 1024];
        rand::Rng::fill(&mut rand::rng(), noise.as_mut_slice());
        fs::create_dir_all(format!("{dir}/big/skills")).unwrap();
        fs::write(format!("{dir}/big/skills/noise"), noise).unwrap();
        let big = config(&board, "big", &format!("{dir}/big"), Agent::Claude);
        assert!(export(&board, &big).await.unwrap_err().text().contains("more than"));
    }

    const SECURITY: &str = r#"#!/bin/bash
items="$(dirname "$0")/keychain"
if [ "$1" = "find-generic-password" ]; then [ -f "$items/$6" ] || exit 44; cat "$items/$6"; echo; exit 0; fi
if [ "$1" = "-i" ]; then
  read -r line
  service=$(printf '%s' "$line" | cut -d'"' -f4)
  data=$(printf '%s' "$line" | cut -d'"' -f6 | sed 's/../\\x&/g')
  printf "$data" > "$items/$service"
fi
"#;
    #[tokio::test]
    async fn on_a_mac_the_login_is_in_the_keychain() {
        let board = board_with(|c| {
            c.platform = "mac-arm64".into();
            c.security_bin = format!("{}/security", c.home);
        })
        .await;
        let home = &board.config.home;
        script(&board.config.security_bin, SECURITY);
        let item = |dir: Option<&str>| {
            let end = dir.map(|d| format!("-{}", &crate::platform::text::hash(d)[..8])).unwrap_or_default();
            format!("{home}/keychain/Claude Code-credentials{end}")
        };
        let new = r#"{"claudeAiOauth":{"accessToken":"new"}}"#;
        let work = format!("{home}/.claude-work");
        write(&item(Some(&work)), new);
        write(&format!("{work}/.claude.json"), r#"{"oauthAccount":{"emailAddress":"me@work"},"hasCompletedOnboarding":true,"projects":{"w":1}}"#);
        let out = export(&board, &config(&board, "work", "~/.claude-work", Agent::Claude)).await.unwrap();
        assert_eq!(out.files, [CREDENTIALS, CLAUDE_JSON]);
        write(&item(None), r#"{"claudeAiOauth":{"accessToken":"old"}}"#);
        write(&format!("{home}/.claude.json"), r#"{"oauthAccount":{"emailAddress":"old@home"},"projects":{"mine":1}}"#);
        let main = config(&board, "main", "~/.claude", Agent::Claude);
        assert_eq!(import(&board, &main, &out.archive, false).await.unwrap_err().wire().unwrap()["_tag"], "Conflict");
        import(&board, &main, &out.archive, true).await.unwrap();
        assert_eq!((read(&item(None)).as_str(), read(&item(Some(&format!("{home}/.claude")))).as_str()), (new, new));
        assert!(!Path::new(&format!("{home}/.claude/{CREDENTIALS}")).exists());
        let told = read(&format!("{home}/.claude.json"));
        for has in [r#""emailAddress":"me@work""#, r#""hasCompletedOnboarding":true"#, r#""mine":1"#] {
            assert!(told.contains(has), "{told}");
        }
        assert!(!told.contains(r#""w":1"#));
        script(&board.config.security_bin, "#!/bin/sh\nexit 44\n");
        assert!(import(&board, &main, &out.archive, true).await.unwrap_err().text().contains("keychain"));
    }
}
