//! What an ACP agent's config offers (apps/server/src/agents/AcpQueries.ts, agents/acp/AcpQueriesLive.ts): its models
//! and efforts, which `<launcher> acp-run --list-models <spec.json>` asks the agent for, with a spec whose working
//! directory is a fresh temp folder (gone once it has answered), the config's command line and home, and nothing
//! else; given up after 30 seconds. It prints one JSON line ([`ModelList`]) and exits 0, or exits 3 when the agent needs
//! a sign-in. The models are kept 10 minutes per config, in memory.
//!
//! HE-150: an Antigravity config's plan limits are `agy usage --json`'s, its official command: Google flags accounts whose
//! quota is read from its internal API. The account has to be the one the config's runs use. `agy` (seen with 1.5.25)
//! keeps one sign-in in the OS's keyring, whatever its home, and only without a keyring (or over SSH) a file in its home;
//! `agy acp` takes that home from `GEMINI_HOME`, but `agy usage` only from `HOME`. So a config with a folder of its own is
//! asked about with a `HOME` made for the question, holding a copy of the folder's sign-in if it has one: `agy` then
//! chooses between the keyring and the file as it does for a run. On a Mac the keychain is found through `HOME`, so a
//! folder without a sign-in file is asked about with the user's own.

use std::collections::HashMap;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use huntaway_platform::proc::{Proc, ProcResult, RunOptions};
use huntaway_protocol::contracts::AgentModel;
use huntaway_protocol::contracts::usage::UsageLimit;
use huntaway_store::rows::agent_config::AgentConfigRow;
use huntaway_store::rows::json::Agent;
use tokio::time::Instant;

use super::session::ModelList;
use super::spec::{AcpSpec, DEFAULT_ACP_PROGRAM, command_line, is_antigravity};
use super::usage::antigravity_limits;
use crate::config_env::config_dir;
use crate::json::js_trim;

/// How long the models are kept.
pub const MODELS_FOR: Duration = Duration::from_secs(600);
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(30);
/// `acp-run --list-models`' exit code for an agent that isn't signed in.
pub const SIGNED_OUT: i32 = 3;

/// The sign-in `agy` keeps in its home without a keyring: the ACP server's, and the CLI's (the one `agy usage` reads).
const TOKENS: [&str; 2] = [
    "antigravity-acp/antigravity-oauth-token",
    "antigravity-cli/antigravity-oauth-token",
];

/// The models in `acp-run --list-models`' output (its first line that reads), each with the agent's efforts; None if
/// none reads.
pub fn models_from_listing(stdout: &str) -> Option<Vec<AgentModel>> {
    stdout
        .split('\n')
        .filter(|l| !js_trim(l).is_empty())
        .find_map(|l| huntaway_store::json_text::from_str::<ModelList>(l).ok())
        .map(|listing| {
            listing
                .models
                .iter()
                .map(|m| AgentModel {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    description: m.description.clone(),
                    is_default: listing.current.as_deref() == Some(m.id.as_str()),
                    efforts: listing.efforts.clone(),
                    default_effort: listing.default_effort.clone(),
                })
                .collect()
        })
}

/// What to say when `acp-run --list-models` exits 3: the agent needs a sign-in, which is the agent's own.
pub fn sign_in_reason(command: Option<&str>) -> String {
    let (program, _) = command_line(command);
    if program == DEFAULT_ACP_PROGRAM {
        format!("Antigravity isn't signed in: sign in by running `{DEFAULT_ACP_PROGRAM}` once")
    } else {
        format!("{program} isn't signed in: sign in by running it once by itself")
    }
}

/// An ACP agent's home (`configEnv.acpHomeEnv`): its config folder, when set, `~` expanded, as `GEMINI_HOME`; blank is
/// the agent's own, and no variable.
pub fn acp_home_env(cfg: &AgentConfigRow, home: &Path) -> Vec<(String, String)> {
    let d = js_trim(&cfg.config_dir);
    if cfg.agent != Agent::Acp || d.is_empty() {
        return vec![];
    }
    let home = home.to_string_lossy();
    let dir = if d == "~" {
        home.into_owned()
    } else if let Some(rest) = d.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        d.to_owned()
    };
    vec![("GEMINI_HOME".into(), dir)]
}

/// The last line of what it said, for a failure's reason.
fn last_line(text: &str) -> String {
    js_trim(js_trim(text).split('\n').next_back().unwrap_or_default())
        .chars()
        .take(300)
        .collect()
}

/// `AcpQueries` against the agent itself.
pub struct AcpQueries {
    exe: Option<String>,
    tmp_dir: PathBuf,
    home: PathBuf,
    agent_env: Vec<(String, Option<String>)>,
    cache: Mutex<HashMap<String, (Instant, Vec<AgentModel>)>>,
}

/// A temp folder, gone when this is dropped.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A new folder `<prefix><random>` in `parent`, which only the user can read (as `mkdtemp` makes one).
fn temp_dir(parent: &Path, prefix: &str) -> std::io::Result<TempDir> {
    for _ in 0..16 {
        let name = format!("{prefix}{}", super::run::make_seed());
        let dir = parent.join(name);
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(TempDir(dir)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("no free temp folder name"))
}

impl AcpQueries {
    /// `exe` is the launcher (`HUNTAWAY_EXE`, else the server's own binary) that runs `acp-run`; `agent_env` what the
    /// server's environment becomes for what it starts for agents (`ServerConfig::agent_env`).
    pub fn new(
        exe: Option<String>,
        tmp_dir: PathBuf,
        home: PathBuf,
        agent_env: Vec<(String, Option<String>)>,
    ) -> AcpQueries {
        AcpQueries {
            exe,
            tmp_dir,
            home,
            agent_env,
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// Asks the agent, in a temp folder that goes once it has answered.
    async fn ask(&self, cfg: &AgentConfigRow, exe: &str) -> Result<ProcResult, String> {
        let dir = temp_dir(&self.tmp_dir, "huntaway-acp-").map_err(|e| e.to_string())?;
        let cwd = dir.0.to_string_lossy().into_owned();
        let (program, args) = command_line(cfg.command.as_deref());
        let spec = AcpSpec {
            cwd: cwd.clone(),
            program,
            args,
            session_id: None,
            model: None,
            effort: None,
            mode: "default".into(),
            system_prompt: String::new(),
            input: false,
            requests_on_output: false,
            mcp_servers: vec![],
            approved_mcp: None,
        };
        let file = format!("{cwd}/spec.json");
        std::fs::write(&file, super::js::stringify(&spec.to_value())).map_err(|e| e.to_string())?;
        let mut env = self.agent_env.clone();
        env.extend(
            acp_home_env(cfg, &self.home)
                .into_iter()
                .map(|(k, v)| (k, Some(v))),
        );
        let out = Proc::new()
            .run(
                exe,
                &["acp-run", "--list-models", &file],
                RunOptions {
                    cwd: Some(dir.0.clone()),
                    timeout: Some(QUERY_TIMEOUT),
                    env,
                    stdin: None,
                },
            )
            .await
            .map_err(|e| e.reason);
        drop(dir);
        out
    }

    /// The models ACP config `cfg` offers (cached 10 minutes per config), or why they can't be listed
    /// (`AcpUnavailable`'s reason).
    pub async fn models(&self, cfg: &AgentConfigRow) -> Result<Vec<AgentModel>, String> {
        let key = format!(
            "{}\0{}\0{}",
            cfg.id,
            cfg.command.as_deref().unwrap_or_default(),
            cfg.config_dir
        );
        if let Some((at, value)) = self.cache.lock().expect("the cache").get(&key)
            && at.elapsed() < MODELS_FOR
        {
            return Ok(value.clone());
        }
        let Some(exe) = &self.exe else {
            return Err("this server wasn't started by its launcher (bin/huntaway), so it can't ask an ACP agent".into());
        };
        let out = self.ask(cfg, exe).await?;
        if out.code == SIGNED_OUT {
            return Err(sign_in_reason(cfg.command.as_deref()));
        }
        if out.code != 0 {
            let said = last_line(&out.stderr);
            return Err(if said.is_empty() {
                format!("acp-run --list-models exited with {}", out.code)
            } else {
                said
            });
        }
        let Some(list) = models_from_listing(&out.stdout) else {
            return Err("the agent's models didn't read".into());
        };
        self.cache
            .lock()
            .expect("the cache")
            .insert(key, (Instant::now(), list.clone()));
        Ok(list)
    }

    /// The home to ask about `cfg`'s account with: the user's (None), or `dir` with the sign-in of its folder.
    fn usage_home(&self, cfg: &AgentConfigRow, dir: &Path) -> std::io::Result<Option<PathBuf>> {
        let folder = config_dir(cfg, &self.home);
        let folder = folder.trim_end_matches('/');
        if folder == format!("{}/.gemini", self.home.display()) {
            return Ok(None);
        }
        for token in TOKENS {
            let signed_in = format!("{folder}/{token}");
            if !Path::new(&signed_in).try_exists()? {
                continue;
            }
            std::fs::create_dir_all(dir.join(".gemini/antigravity-cli"))?;
            std::fs::copy(signed_in, dir.join(".gemini").join(TOKENS[1]))?;
            return Ok(Some(dir.to_owned()));
        }
        Ok((!cfg!(target_os = "macos")).then(|| dir.to_owned()))
    }

    /// `agy usage --json` for `cfg`'s account, in a temp folder that goes once it has answered.
    async fn ask_usage(&self, cfg: &AgentConfigRow) -> Result<ProcResult, String> {
        let dir = temp_dir(&self.tmp_dir, "huntaway-agy-").map_err(|e| e.to_string())?;
        let home = self.usage_home(cfg, &dir.0).map_err(|e| e.to_string())?;
        let mut env = self.agent_env.clone();
        if let Some(home) = home {
            env.push(("HOME".into(), Some(home.display().to_string())));
        }
        env.push(("AGY_CLI_DISABLE_AUTO_UPDATE".into(), Some("true".into())));
        let (program, _) = command_line(cfg.command.as_deref());
        Proc::new()
            .run(
                &program,
                &["usage", "--json"],
                RunOptions {
                    cwd: Some(dir.0.clone()),
                    timeout: Some(QUERY_TIMEOUT),
                    env,
                    stdin: None,
                },
            )
            .await
            .map_err(|e| e.reason)
    }

    /// HE-150: the plan limits of the account an Antigravity config's agents use, or why they can't be read. Another ACP
    /// agent's can't be.
    pub async fn limits(&self, cfg: &AgentConfigRow) -> Result<Vec<UsageLimit>, String> {
        let command = cfg.command.as_deref();
        if cfg.agent != Agent::Acp || !is_antigravity("acp", command) {
            return Err("Only Antigravity's limits can be read".into());
        }
        let out = self.ask_usage(cfg).await?;
        if out.code != 0 {
            let said = last_line(&out.stderr);
            return Err(
                if out.stderr.to_ascii_lowercase().contains("please sign in") {
                    sign_in_reason(command)
                } else if out.stderr.contains("unexpected argument \"usage\"") {
                    "Update Antigravity to 1.5.22 or later to see its limits".into()
                } else if said.is_empty() {
                    format!("agy usage exited with {}", out.code)
                } else {
                    said
                },
            );
        }
        antigravity_limits(&out.stdout).ok_or_else(|| "Antigravity's limits didn't read".into())
    }
}
