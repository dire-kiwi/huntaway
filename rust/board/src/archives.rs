//! A config's login and settings as one host hands them to another (apps/server/src/profiles/ConfigArchives.ts, 6.11):
//! a gzipped tar of a fixed list of entries, in base64. Plain calls (`configs.exportArchive`, `configs.importArchive`),
//! so that copying a config between hosts is an export on one and an import on the other.
//!
//! HE-87: a Claude config's login goes as `.credentials.json` whichever host it's on, though on macOS Claude Code keeps
//! it in the keychain ([`crate::claude_login`]): a Mac's export takes it from there, and a Mac's import puts it there.
//! For a config in `~/.claude`, which a plain `claude` in a terminal uses too, its account (`oauthAccount` in
//! `.claude.json`) goes into `~/.claude.json` as well, where that `claude` reads it.

use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use huntaway_platform::db::Db;
use huntaway_platform::files::read_text;
use huntaway_protocol::errors::{ConflictReason, RpcError};
use huntaway_protocol::json_text;
use huntaway_protocol::rpc::config_archives::{ConfigArchive, ImportArchiveSuccess};
use huntaway_store::rows::agent_config::{self, AgentConfigRow};
use huntaway_store::rows::json::Agent;

use indexmap::IndexMap;
use serde_json::value::RawValue;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::Fail;
use crate::claude_login::ClaudeLogins;
use crate::projects::expand_tilde;

/// What makes a Claude Code config folder usable elsewhere. History, caches and snapshots stay put.
pub const CLAUDE_ENTRIES: &[&str] = &[
    ".credentials.json",
    ".claude.json",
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
];

/// The same for a Codex home. Sessions, logs and its databases stay put.
pub const CODEX_ENTRIES: &[&str] = &[
    "auth.json",
    "config.toml",
    "AGENTS.md",
    "skills",
    "rules",
    "prompts",
];

/// The same for an ACP agent's home (HE-69): Antigravity's (`GEMINI_HOME`, `~/.gemini`).
pub const ACP_ENTRIES: &[&str] = &[
    "antigravity-acp/acp_token.json",
    "antigravity-acp/settings.json",
    "settings.json",
    "GEMINI.md",
    "config",
];

/// Where a plain `claude` keeps its settings and account, beside a `~/.claude` folder rather than in it.
const HOME_CLAUDE_JSON: &str = ".claude.json";
/// What of `.claude.json` says whose login it is, and that Claude Code needn't ask for one.
const ACCOUNT_KEYS: &[&str] = &["oauthAccount", "hasCompletedOnboarding"];

/// The most an archive may be before base64: its base64 and the call around it fit in the 16 MiB message a host's
/// listener takes, so it can be imported on another host.
pub const MAX_ARCHIVE: usize = 12 * 1024 * 1024 - 64 * 1024;

/// How long tar may take.
const TAR_TIME: Duration = Duration::from_secs(600);

fn invalid(field: &str, reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::invalid(field, reason))
}

/// tar couldn't be run (`ArchiveUnavailable`, the RPC's `Unavailable` `tar`).
fn unavailable(reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::Unavailable {
        what: "tar".into(),
        reason: reason.into(),
    })
}

/// Standard base64 with its padding, as the old server's decoder took it (`decodeArchive`).
pub fn decode_archive(text: &str) -> Result<Vec<u8>, Fail> {
    let s = text.trim();
    let bad = || invalid("archive", "bad archive: Invalid input length or symbol");
    let body = s.trim_end_matches('=');
    let pad = s.len() - body.len();
    if !s.len().is_multiple_of(4)
        || pad > 2
        || !body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
    {
        return Err(bad());
    }
    STANDARD.decode(s).map_err(|_| bad())
}

/// Where a config's files are, which of them a copy takes, and the file holding its login (`configFiles`).
pub struct ConfigFiles {
    pub dir: String,
    pub entries: &'static [&'static str],
    pub login: &'static str,
}

pub fn config_files(row: &AgentConfigRow, home: &str) -> ConfigFiles {
    let given = row.config_dir.trim();
    let (fallback, entries, login) = match row.agent {
        Agent::Codex => ("~/.codex", CODEX_ENTRIES, "auth.json"),
        Agent::Acp => ("~/.gemini", ACP_ENTRIES, "antigravity-acp/acp_token.json"),
        _ => ("~/.claude", CLAUDE_ENTRIES, ".credentials.json"),
    };
    ConfigFiles {
        dir: expand_tilde(if given.is_empty() { fallback } else { given }, home),
        entries,
        login,
    }
}

/// `path.join(a, b)` for the plain names here.
fn join(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}

/// A reader's bytes to its end; None once there are more than `max` (no more are kept).
async fn collect(mut r: impl AsyncRead + Unpin, max: usize) -> std::io::Result<Option<Vec<u8>>> {
    let mut kept = vec![];
    let mut size = 0usize;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = r.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        size += n;
        if size <= max {
            kept.extend_from_slice(&buf[..n]);
        }
    }
    Ok((size <= max).then_some(kept))
}

struct Tar {
    code: i32,
    /// None when it was longer than [`MAX_ARCHIVE`].
    stdout: Option<Vec<u8>>,
    stderr: String,
}

/// tar with `args`, fed `input`.
async fn tar(args: &[String], input: Vec<u8>) -> Result<Tar, Fail> {
    let run = async {
        let mut child = tokio::process::Command::new("tar")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut stdin = child.stdin.take();
        let feed = async move {
            if let Some(s) = stdin.as_mut() {
                let _ = s.write_all(&input).await;
            }
            drop(stdin);
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let (_, out, err, status) = tokio::join!(
            feed,
            async {
                match stdout {
                    Some(s) => collect(s, MAX_ARCHIVE).await,
                    None => Ok(Some(vec![])),
                }
            },
            async {
                match stderr {
                    Some(s) => collect(s, 64 * 1024).await,
                    None => Ok(Some(vec![])),
                }
            },
            child.wait()
        );
        let err = err?;
        Ok::<_, std::io::Error>(Tar {
            code: status?.code().unwrap_or(-1),
            stdout: out?,
            stderr: match err {
                Some(e) => String::from_utf8_lossy(&e).into_owned(),
                None => "(a long error)".into(),
            },
        })
    };
    match tokio::time::timeout(TAR_TIME, run).await {
        Err(_) => Err(unavailable("tar took more than 10 minutes")),
        Ok(Err(e)) => Err(unavailable(format!("tar: {e}"))),
        Ok(Ok(t)) => Ok(t),
    }
}

/// Exporting and importing an agent config's login and settings (`ConfigArchives`).
pub struct ConfigArchives {
    db: Arc<Db>,
    home: String,
    logins: ClaudeLogins,
}

/// A folder of the system's temporary one, removed when dropped.
struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(text.as_bytes())
}

/// A JSON object's fields in their order, each value as the file writes it: those a change leaves alone go back as they
/// were (their numbers, escapes and spacing).
type Fields = IndexMap<String, Box<RawValue>>;

fn fields_of(text: &str) -> serde_json::Result<Fields> {
    // Half an emoji in a value is skipped over as it is; one in a key only the lenient read takes.
    serde_json::from_str(text).or_else(|_| json_text::from_str(text))
}

/// Replaces the user's file at `path` (through a symlink, the file it leads to) with `text` in one step: whole or not at
/// all, with the mode it had (0600 for a new one).
fn replace_file(path: &Path, text: &str) -> std::io::Result<()> {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let mode = std::fs::metadata(&real).map_or(0o600, |m| m.permissions().mode() & 0o7777);
    let mut tmp = real.clone().into_os_string();
    tmp.push(".huntaway-copy");
    let tmp = Path::new(&tmp);
    // One left by a copy that was cut short may have another mode.
    let _ = std::fs::remove_file(tmp);
    let done = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(tmp)?;
        f.write_all(text.as_bytes())?;
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        std::fs::rename(tmp, &real)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    done
}

impl ConfigArchives {
    pub fn new(db: Arc<Db>, home: &str, logins: ClaudeLogins) -> ConfigArchives {
        ConfigArchives {
            db,
            home: home.to_owned(),
            logins,
        }
    }

    fn row(&self, id: &str) -> Result<AgentConfigRow, Fail> {
        self.db
            .read(|c| agent_config::get(c, id))?
            .ok_or_else(|| Fail::Error(RpcError::not_found("agent config", id)))
    }

    /// Whether the config is a Claude one in `~/.claude`, which a plain `claude` in a terminal uses too.
    fn terminal_claude(&self, row: &AgentConfigRow, dir: &str) -> bool {
        row.agent != Agent::Codex
            && row.agent != Agent::Acp
            && dir.trim_end_matches('/') == join(&self.home, ".claude")
    }

    /// The config's files (`Invalid` `config_dir` when it has none of them).
    pub async fn export_archive(&self, id: &str) -> Result<ConfigArchive, Fail> {
        let row = self.row(id)?;
        let files = config_files(&row, &self.home);
        let present: Vec<&str> = files
            .entries
            .iter()
            .copied()
            .filter(|e| Path::new(&join(&files.dir, e)).exists())
            .collect();
        // A Claude config's login is staged beside the folder: on a Mac it's in the keychain, not the file. So is a
        // plain `claude`'s `.claude.json` (in the home folder) for a `~/.claude` that has none of its own.
        let mut staged: Vec<(&str, String)> = vec![];
        if files.login == ".credentials.json" {
            if let Some(login) = self.logins.of(&row.config_dir).read().await {
                staged.push((".credentials.json", login));
            }
            if self.terminal_claude(&row, &files.dir)
                && !present.contains(&".claude.json")
                && let Ok(home) = read_text(join(&self.home, HOME_CLAUDE_JSON))
            {
                staged.push((".claude.json", home));
            }
        }
        let from_dir: Vec<&str> = present
            .iter()
            .copied()
            .filter(|e| !staged.iter().any(|(n, _)| n == e))
            .collect();
        if from_dir.is_empty() && staged.is_empty() {
            return Err(invalid(
                "config_dir",
                format!("nothing to copy in {}", files.dir),
            ));
        }
        let mut args: Vec<String> = vec!["czf".into(), "-".into()];
        let mut _tmp = None;
        if !staged.is_empty() {
            let dir = std::env::temp_dir().join(format!("huntaway-login-{}", crate::new_id()));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .map_err(|e| unavailable(e.to_string()))?;
            let tmp = TempDir(dir);
            for (name, text) in &staged {
                write_private(&tmp.0.join(name), text).map_err(|e| unavailable(e.to_string()))?;
            }
            args.push("-C".into());
            args.push(tmp.0.to_string_lossy().into_owned());
            args.extend(staged.iter().map(|(n, _)| (*n).to_owned()));
            _tmp = Some(tmp);
        }
        if !from_dir.is_empty() {
            args.push("-C".into());
            args.push(files.dir.clone());
            args.extend(from_dir.iter().map(|e| (*e).to_owned()));
        }
        let out = tar(&args, vec![]).await?;
        drop(_tmp);
        if out.code != 0 {
            return Err(invalid("config_dir", format!("tar failed: {}", out.stderr)));
        }
        let Some(stdout) = out.stdout else {
            return Err(invalid(
                "config_dir",
                format!(
                    "{} packs to more than {} MiB, more than a host takes in one call",
                    files.dir,
                    MAX_ARCHIVE / 1024 / 1024
                ),
            ));
        };
        let names: Vec<&str> = staged.iter().map(|(n, _)| *n).chain(from_dir).collect();
        Ok(ConfigArchive {
            archive: STANDARD.encode(&stdout),
            files: files
                .entries
                .iter()
                .filter(|e| names.contains(e))
                .map(|e| (*e).to_owned())
                .collect(),
            bytes: stdout.len() as i64,
        })
    }

    /// A plain `claude`'s `~/.claude.json` told whose the copied login is (the rest of it is this host's own). One that's
    /// there but can't be read as an object is left as it is, and said: it holds the user's projects and settings. (The
    /// TypeScript starts such a file again from `{}`.)
    fn tell_terminal_claude(&self, dir: &str) -> Result<(), String> {
        let Some(copied) = read_text(join(dir, ".claude.json"))
            .ok()
            .and_then(|t| fields_of(&t).ok())
        else {
            return Ok(());
        };
        let file = join(&self.home, HOME_CLAUDE_JSON);
        let left = |why: String| {
            format!(
                "{why}, so it was left as it is: the config's files were copied, but not its account into that file"
            )
        };
        let mut own = match read_text(&file) {
            Ok(t) if t.trim().is_empty() => Fields::new(),
            Ok(t) => fields_of(&t).map_err(|e| left(format!("it isn't a JSON object ({e})")))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Fields::new(),
            Err(e) => return Err(left(format!("it can't be read ({e})"))),
        };
        for key in ACCOUNT_KEYS {
            if let Some(v) = copied.get(*key) {
                own.insert((*key).to_owned(), v.clone());
            }
        }
        let text = serde_json::to_string(&own).map_err(|e| e.to_string())?;
        replace_file(Path::new(&file), &text).map_err(|e| e.to_string())
    }

    /// Unpacks `archive` into the config's folder (made, 0700). Refused (`in_use`) when the folder has a login and
    /// `overwrite` isn't set. The folder it went into.
    pub async fn import_archive(
        &self,
        id: &str,
        archive: &str,
        overwrite: bool,
    ) -> Result<ImportArchiveSuccess, Fail> {
        let row = self.row(id)?;
        let files = config_files(&row, &self.home);
        let claude = files.login == ".credentials.json";
        let login = self.logins.of(&row.config_dir);
        let has_login = if claude {
            login.read().await.is_some()
        } else {
            Path::new(&join(&files.dir, files.login)).exists()
        };
        if !overwrite && has_login {
            return Err(Fail::Error(RpcError::Conflict {
                reason: ConflictReason::InUse,
                detail: format!(
                    "{} already has a login; choose overwrite to replace it",
                    files.dir
                ),
            }));
        }
        let bytes = decode_archive(archive)?;
        std::fs::create_dir_all(&files.dir).map_err(|e| unavailable(e.to_string()))?;
        let _ = std::fs::set_permissions(&files.dir, std::fs::Permissions::from_mode(0o700));
        let listed = tar(&["tzf".into(), "-".into()], bytes.clone()).await?;
        if listed.code != 0 {
            return Err(invalid("archive", format!("tar failed: {}", listed.stderr)));
        }
        let Some(list) = listed.stdout else {
            return Err(invalid("archive", "it lists too many files"));
        };
        let entries: Vec<String> = String::from_utf8_lossy(&list)
            .split('\n')
            .map(|l| {
                let l = l.strip_prefix("./").unwrap_or(l);
                l.strip_suffix('/').unwrap_or(l).to_owned()
            })
            .collect();
        let has = |name: &str| entries.iter().any(|e| e == name);
        let out = tar(
            &["xzf".into(), "-".into(), "-C".into(), files.dir.clone()],
            bytes,
        )
        .await?;
        if out.code != 0 {
            return Err(invalid("archive", format!("tar failed: {}", out.stderr)));
        }
        if claude && self.logins.mac && has(".credentials.json") {
            let copied = read_text(&login.file).map_err(|e| unavailable(e.to_string()))?;
            login.save_in_keychain(&copied).await.map_err(unavailable)?;
            // As Claude Code does once its login is in the keychain.
            let _ = std::fs::remove_file(&login.file);
        }
        if claude && self.terminal_claude(&row, &files.dir) && has(".claude.json") {
            self.tell_terminal_claude(&files.dir)
                .map_err(|e| unavailable(format!("~/.claude.json: {e}")))?;
        }
        Ok(ImportArchiveSuccess { dir: files.dir })
    }
}
