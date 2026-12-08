//! The server's configuration (apps/server/src/platform/ServerConfig.ts): `serve`'s flags, each with its `HUNTAWAY_*`
//! variable as a fallback, and the rest of the environment, read once. This module is the one place the server's own
//! environment is read; tests build a [`ServerConfig`] with [`ServerConfig::test`].

use std::path::{Path, PathBuf};

use clap::{ArgAction, Args};
use serde::Deserialize;

use crate::StartupError;

/// The version of this build, as `--version` and `/api/health` give it: the TS server's (`VERSION`), as the two are one
/// board. A release sets it when it packages the server.
pub const VERSION: &str = "0.1.0";

/// The default listening address.
pub const DEFAULT_HOST: &str = "0.0.0.0";

/// HE-35: the image Spaces are built on: Cua's Linux image, Ubuntu with XFCE, spacesd, Cua Driver and Node.
pub const SPACES_IMAGE: &str = "ghcr.io/trycua/linux:24.04";

/// `serve`'s flags (`serveFlags`), with the TS server's descriptions, so that `huntaway-rs serve --help` lists what
/// `huntaway serve --help` does and one command line starts either server.
#[derive(Debug, Clone, Args)]
pub struct ServeFlags {
    /// Address to listen on (default 0.0.0.0; 127.0.0.1 for a read-only rehearsal)
    #[arg(long, env = "HUNTAWAY_HOST")]
    pub host: Option<String>,
    /// Port to listen on (0 picks a free one)
    #[arg(long, env = "HUNTAWAY_PORT", default_value_t = 7879)]
    pub port: u16,
    /// The board's data folder (default ~/.local/share/huntaway-effect)
    #[arg(long, env = "HUNTAWAY_DATA_DIR")]
    pub data_dir: Option<PathBuf>,
    /// The built web UI to serve (default apps/web/dist of this checkout)
    #[arg(long, env = "HUNTAWAY_UI_DIR")]
    pub ui_dir: Option<PathBuf>,
    /// This host's name
    #[arg(long, env = "HUNTAWAY_NAME")]
    pub name: Option<String>,
    /// The board token (default: the data folder's auth_token, made on first start)
    #[arg(long, env = "HUNTAWAY_TOKEN", hide_env_values = true)]
    pub token: Option<String>,
    /// Seed a Default profile with a Demo project on a board with no profiles
    #[arg(long, env = "HUNTAWAY_DEMO", action = ArgAction::SetTrue)]
    pub demo: bool,
    /// Give the token to any browser that asks (previews and test servers)
    #[arg(long, env = "HUNTAWAY_OPEN_TOKEN", action = ArgAction::SetTrue)]
    pub open_token: bool,
    /// NAME=DIR: make sure a profile of that name exists, on that Claude config folder (repeatable)
    #[arg(long = "profile")]
    pub profiles: Vec<String>,
    /// Start even when the database cannot be backed up before migrating
    #[arg(long, env = "HUNTAWAY_SKIP_DB_BACKUP", action = ArgAction::SetTrue)]
    pub skip_db_backup: bool,
    /// The ia-shim binary agents run under (default: the checkout's target/{release,debug}, else beside bin/huntaway)
    #[arg(long, env = "HUNTAWAY_SHIM_BIN")]
    pub shim_bin: Option<PathBuf>,
    /// The Claude Code program agents' runs start (default claude, on PATH)
    #[arg(long, env = "HUNTAWAY_CLAUDE_BIN")]
    pub claude_bin: Option<String>,
    /// The GitHub CLI the gh tools and the board's own GitHub calls run (default gh, on PATH)
    #[arg(long, env = "HUNTAWAY_GH_BIN")]
    pub gh_bin: Option<String>,
    /// The Codex program Codex runs and queries start (default codex, on PATH)
    #[arg(long, env = "HUNTAWAY_CODEX_BIN")]
    pub codex_bin: Option<String>,
    /// Run no agent at all (test servers)
    #[arg(long, env = "HUNTAWAY_NO_AGENTS", action = ArgAction::SetTrue)]
    pub no_agents: bool,
    /// URL[,URL]: hubs to dial in to as one of their hosts (with --hub-token)
    #[arg(long, env = "HUNTAWAY_HUB")]
    pub hub: Option<String>,
    /// The hub token of the hubs given with --hub
    #[arg(long, env = "HUNTAWAY_HUB_TOKEN", hide_env_values = true)]
    pub hub_token: Option<String>,
    /// Neither answer nor send mDNS queries for other hosts (test servers)
    #[arg(long, env = "HUNTAWAY_NO_DISCOVERY", action = ArgAction::SetTrue)]
    pub no_discovery: bool,
    /// The source checkout to rebuild from (default: the checkout this server runs from, if any)
    #[arg(long, env = "HUNTAWAY_SOURCE_DIR")]
    pub source_dir: Option<PathBuf>,
    /// URL of a deployment of the board whose commit this host offers to update to
    #[arg(long, env = "HUNTAWAY_UPDATE_FROM")]
    pub update_from: Option<String>,
    /// OWNER/REPO: update from that GitHub repository's releases
    #[arg(long, env = "HUNTAWAY_RELEASE_UPDATES")]
    pub release_updates: Option<String>,
    /// The ClickHouse telemetry goes to while the host's settings have none (http://USER:PASSWORD@HOST:8123/DATABASE)
    #[arg(long, env = "HUNTAWAY_TELEMETRY_URL")]
    pub telemetry_url: Option<String>,
}

impl ServeFlags {
    /// Every flag at its default, as `huntaway token` takes them.
    pub fn defaults() -> ServeFlags {
        #[derive(clap::Parser)]
        struct Defaults {
            #[command(flatten)]
            flags: ServeFlags,
        }
        <Defaults as clap::Parser>::parse_from(["huntaway-rs"]).flags
    }
}

/// The variables `huntaway serve` takes its settings from, which a service manager or the desktop app may have given
/// this server (`SERVE_ENV`). Agents' runs, and what the server starts for agents and projects, do not get them: a
/// server an agent starts itself would otherwise use this one's data folder, port, hubs, tokens and release updates.
pub const SERVE_ENV: &[&str] = &[
    "HUNTAWAY_HOST",
    "HUNTAWAY_PORT",
    "HUNTAWAY_DATA_DIR",
    "HUNTAWAY_UI_DIR",
    "HUNTAWAY_SOURCE_DIR",
    "HUNTAWAY_UPDATE_FROM",
    "HUNTAWAY_RELEASE_UPDATES",
    "HUNTAWAY_RELEASE_API",
    "HUNTAWAY_NAME",
    "HUNTAWAY_HUB",
    "HUNTAWAY_HUB_TOKEN",
    "HUNTAWAY_TOKEN",
    "HUNTAWAY_DEMO",
    "HUNTAWAY_OPEN_TOKEN",
    "HUNTAWAY_PROFILES",
    "HUNTAWAY_DESKTOP_VERSION",
    "HUNTAWAY_DESKTOP_SHELL",
    "HUNTAWAY_DESKTOP_INSTALL",
    "HUNTAWAY_BUNDLED_SERVER",
    "HUNTAWAY_TELEMETRY_URL",
    "HUNTAWAY_SKIP_DB_BACKUP",
    "HUNTAWAY_NO_AGENTS",
    "HUNTAWAY_NO_DISCOVERY",
    "HUNTAWAY_SSH_BIN",
    "HUNTAWAY_GH_BIN",
    "HUNTAWAY_ASANA_URL",
    "HUNTAWAY_CUA_DRIVER",
    "HUNTAWAY_CUA_DRIVER_RELEASE",
    "HUNTAWAY_DESKTOP_LOCKED",
    "HUNTAWAY_DOCKER",
    "HUNTAWAY_SPACES_IMAGE",
    "HUNTAWAY_CHROME",
    "HUNTAWAY_CHROME_RELEASE",
    "HUNTAWAY_CHROME_SANDBOX",
    "HUNTAWAY_TASK_ID",
];

/// What the TS server takes out of its own environment at the start (`takeSupervisor`), so nothing it starts sees them.
/// The Rust server can't change its environment safely once threads run, so these are removed from every child's.
pub const SUPERVISOR_ENV: &[&str] = &["HUNTAWAY_RESTART_FILE", "HUNTAWAY_SUPERVISOR_PID"];

/// 6.10: a Cua Driver release archive: where it is, and what it must be.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CuaReleaseConfig {
    pub version: String,
    pub url: String,
    pub bytes: i64,
    pub sha256: String,
}

/// HE-62: a chrome-headless-shell archive: where it is, what it must be, and the program's path inside it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChromeReleaseConfig {
    pub version: String,
    pub url: String,
    pub bytes: i64,
    pub sha256: String,
    pub program: String,
}

/// `bin/huntaway`'s restart file and process id, when the launcher is this process's parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Supervisor {
    /// None when only the pid was given (a test that wants the server to stop with it).
    pub file: Option<PathBuf>,
    pub pid: u32,
}

/// The server's configuration: the flags resolved and the environment read (`ServerConfigShape`, field for field but
/// the Node-only `nodeBin`).
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    /// Absolute, `~` expanded; not yet resolved through symbolic links (`DataDir` does that).
    pub data_dir: PathBuf,
    /// The built UI given (`--ui-dir`, or a release's `ui/`); None for this checkout's `apps/web/dist`
    /// ([`ServerConfig::ui_root`]).
    pub ui_dir: Option<PathBuf>,
    /// HE-129: the board's built-in skills: a release's `skills/` beside its launcher; None for this checkout's.
    pub skills_dir: Option<PathBuf>,
    pub name: Option<String>,
    /// A token given on the command line or in the environment, which then replaces the data folder's `auth_token`.
    pub token: Option<String>,
    pub demo: bool,
    pub open_token: bool,
    /// `--profile NAME=DIR` pairs.
    pub profiles: Vec<(String, PathBuf)>,
    pub skip_db_backup: bool,
    pub version: String,
    /// The commit this server runs, when known: a release's `build.json`, else `HUNTAWAY_COMMIT`.
    pub commit: Option<String>,
    /// The machine's home folder (`HOME`, else `/`), for defaults and `~` in paths.
    pub home: PathBuf,
    pub shim_bin: Option<PathBuf>,
    pub claude_bin: String,
    pub gh_bin: String,
    /// The server's `PATH`.
    pub path: String,
    /// `$XDG_CACHE_HOME`, else `~/.cache`.
    pub cache_dir: PathBuf,
    /// The SSH config `ssh -G` reads; None for the user's own. Tests give `/dev/null`.
    pub ssh_config: Option<PathBuf>,
    pub codex_bin: String,
    /// `HUNTAWAY_ANTIGRAVITY_BIN`: the Antigravity CLI (default `agy`) images are generated with where a profile has no
    /// config of its own (HE-148).
    pub antigravity_bin: String,
    pub no_agents: bool,
    /// The launcher this server was started by (`HUNTAWAY_EXE`), if any.
    pub exe: Option<PathBuf>,
    /// `TMPDIR`, else `/tmp`, without a trailing slash.
    pub tmp_dir: PathBuf,
    /// The root of the tasks' temp folders when it isn't the usual one in `tmp_dir` (tests).
    pub task_tmp_root: Option<PathBuf>,
    /// `--hub URL[,URL]`, without trailing slashes.
    pub hubs: Vec<String>,
    pub hub_token: Option<String>,
    pub no_discovery: bool,
    pub ssh_bin: String,
    /// `--source-dir`, else the checkout this server runs from (a root with `Cargo.toml` and `apps/web/package.json`);
    /// None for a release.
    pub source_dir: Option<PathBuf>,
    pub update_from: Option<String>,
    /// `--release-updates`: `OWNER/REPO`.
    pub release_repo: Option<String>,
    /// `HUNTAWAY_RELEASE_API`, else GitHub's.
    pub release_api: String,
    /// `<os>-<arch>` as release assets name it (`linux-x64`, `mac-arm64`).
    pub platform: String,
    pub desktop_version: Option<String>,
    pub desktop_shell: Option<String>,
    pub desktop_install: Option<String>,
    pub bundled_server: Option<String>,
    /// A release package (a `build.json` beside its launcher).
    pub release: bool,
    pub supervisor: Option<Supervisor>,
    /// The arguments this server was started with (after the program).
    pub args: Vec<String>,
    /// Every `HUNTAWAY_*` variable of this server's environment, sorted by name.
    pub huntaway_env: Vec<(String, String)>,
    pub login_shell: String,
    pub user: String,
    pub cwd: PathBuf,
    pub config_home: PathBuf,
    pub runtime_dir: Option<PathBuf>,
    pub asana_url: String,
    pub cua_driver: Option<PathBuf>,
    pub cua_release: Option<CuaReleaseConfig>,
    pub docker_bin: String,
    pub tailcat_bin: String,
    pub security_bin: String,
    pub spaces_image: String,
    pub chrome_bin: Option<PathBuf>,
    pub chrome_release: Option<ChromeReleaseConfig>,
    pub chrome_sandbox: bool,
    pub desktop_locked: Option<bool>,
    pub telemetry_url: Option<String>,
    /// The server's environment makes Claude Code export telemetry of its own (`CLAUDE_CODE_ENABLE_TELEMETRY`, `OTEL_*`).
    pub own_telemetry_env: bool,
    pub claude_config_dir: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
    /// A stall of this many ms or more is logged (`HUNTAWAY_LAG_LOG_MS`, default 250; 0: none).
    pub lag_log_ms: f64,
}

/// Where the environment comes from: the process's, or a test's.
pub trait Env {
    /// A variable, if set (possibly empty).
    fn var(&self, name: &str) -> Option<String>;
    /// Every variable.
    fn vars(&self) -> Vec<(String, String)>;
}

/// The process's environment.
pub struct ProcessEnv;

impl Env for ProcessEnv {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
    fn vars(&self) -> Vec<(String, String)> {
        std::env::vars().collect()
    }
}

/// A fixed environment, for tests.
impl Env for Vec<(String, String)> {
    fn var(&self, name: &str) -> Option<String> {
        self.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
    }
    fn vars(&self) -> Vec<(String, String)> {
        self.clone()
    }
}

/// Text trimmed, or None when there's none.
fn non_blank(text: Option<String>) -> Option<String> {
    text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty())
}

/// A GitHub repository named as `OWNER/REPO`, or None.
pub fn owner_repo(repo: &str) -> Option<String> {
    let trimmed = repo.trim();
    let part = |p: &str| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
    };
    match trimmed.split_once('/') {
        Some((owner, name)) if part(owner) && part(name) => Some(trimmed.to_owned()),
        _ => None,
    }
}

/// The commit a server without a checkout runs: its release's, else (not for a release) its deployment's
/// (`HUNTAWAY_COMMIT`).
pub fn pick_commit(
    built: Option<&str>,
    deployed: Option<&str>,
    is_release: bool,
) -> Option<String> {
    let clean = |c: Option<&str>| {
        c.map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_owned)
    };
    clean(built).or(if is_release { None } else { clean(deployed) })
}

/// What a release package says of itself in `build.json`, beside its launcher.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReleaseBuild {
    pub version: String,
    #[serde(default)]
    pub commit: Option<String>,
}

/// The `build.json` beside the launcher `exe`, when this server is a release package.
pub fn release_build(exe: Option<&Path>) -> Result<Option<ReleaseBuild>, StartupError> {
    let Some(exe) = exe else { return Ok(None) };
    let file = exe.parent().unwrap_or(Path::new("")).join("build.json");
    let Ok(text) = std::fs::read_to_string(&file) else {
        return Ok(None);
    };
    serde_json::from_str(&text).map(Some).map_err(|e| {
        StartupError(format!(
            "can't read the build.json beside {}: {e}",
            exe.display()
        ))
    })
}

/// `~` and `~/…` as `home`.
pub fn expand_tilde(path: &Path, home: &Path) -> PathBuf {
    match path.to_str() {
        Some("~") => home.to_path_buf(),
        Some(p) if p.starts_with("~/") => home.join(&p[2..]),
        _ => path.to_path_buf(),
    }
}

/// `p` made absolute against the current folder.
pub fn absolute(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|d| d.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    }
}

/// The checkout this binary was built in: the first folder above it with a `Cargo.toml` and `apps/web/`, as the TS
/// server finds its own (`thisCheckout`). None for a binary outside a checkout.
pub fn this_checkout() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    exe.ancestors()
        .skip(1)
        .find(|d| d.join("Cargo.toml").is_file() && d.join("apps/web").is_dir())
        .map(Path::to_path_buf)
}

fn platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "mac",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

impl ServerConfig {
    /// From the parsed flags and the process's environment (`ServerConfig.layerFrom`, `serveArgs`).
    pub fn from_flags(flags: ServeFlags) -> Result<ServerConfig, StartupError> {
        ServerConfig::from_flags_in(flags, &ProcessEnv)
    }

    /// From the parsed flags and `env`.
    pub fn from_flags_in(flags: ServeFlags, env: &dyn Env) -> Result<ServerConfig, StartupError> {
        let text = |name: &str| non_blank(env.var(name));
        let or_empty = |name: &str| env.var(name).unwrap_or_default();
        let home = PathBuf::from(env.var("HOME").unwrap_or_else(|| "/".into()));
        let expand = |p: &Path| expand_tilde(p, &home);
        let data_home = env
            .var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let exe = env.var("HUNTAWAY_EXE").map(PathBuf::from);
        let build = release_build(exe.as_deref())?;
        let tmp = env.var("TMPDIR").unwrap_or_else(|| "/tmp".into());
        let tmp_dir = if tmp.len() > 1 && tmp.ends_with('/') {
            tmp[..tmp.len() - 1].to_owned()
        } else {
            tmp
        };
        let cache_home = or_empty("XDG_CACHE_HOME");
        let json = |name: &str| -> Result<Option<serde_json::Value>, StartupError> {
            match env.var(name) {
                None => Ok(None),
                Some(text) => serde_json::from_str(&text)
                    .map(Some)
                    .map_err(|e| StartupError(format!("{name} isn't JSON: {e}"))),
            }
        };
        let cua_release = json("HUNTAWAY_CUA_DRIVER_RELEASE")?
            .map(serde_json::from_value::<CuaReleaseConfig>)
            .transpose()
            .map_err(|e| StartupError(format!("HUNTAWAY_CUA_DRIVER_RELEASE: {e}")))?;
        let chrome_release = json("HUNTAWAY_CHROME_RELEASE")?
            .map(serde_json::from_value::<ChromeReleaseConfig>)
            .transpose()
            .map_err(|e| StartupError(format!("HUNTAWAY_CHROME_RELEASE: {e}")))?;
        let lag_log_ms = env
            .var("HUNTAWAY_LAG_LOG_MS")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|n| n.is_finite() && *n >= 0.0)
            .unwrap_or(250.0);
        let profiles = flags
            .profiles
            .iter()
            .filter_map(|pair| match pair.find('=') {
                Some(at) if at > 0 => {
                    Some((pair[..at].to_owned(), expand(Path::new(&pair[at + 1..]))))
                }
                _ => None,
            })
            .collect();
        // The source checkout: given, else (not for a release) the one this binary was built in; only a folder with
        // a Cargo.toml and apps/web/package.json counts.
        let candidate = match &flags.source_dir {
            Some(d) => Some(absolute(&expand(d))),
            None if build.is_none() => this_checkout(),
            None => None,
        };
        let source_dir = candidate
            .and_then(|c| std::fs::canonicalize(&c).ok())
            .filter(|d| {
                d.join("Cargo.toml").is_file() && d.join("apps/web/package.json").is_file()
            });
        let release_repo = match flags.release_updates.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(repo) => Some(owner_repo(repo).ok_or_else(|| {
                StartupError(format!("--release-updates \"{repo}\" isn't OWNER/REPO"))
            })?),
        };
        let update_from = flags
            .update_from
            .as_deref()
            .map(|u| u.trim().trim_end_matches('/').to_owned())
            .filter(|u| !u.is_empty());
        let supervisor = env
            .var("HUNTAWAY_SUPERVISOR_PID")
            .and_then(|p| p.trim().parse::<u32>().ok())
            .filter(|&pid| pid > 1 && std::os::unix::process::parent_id() == pid)
            .map(|pid| Supervisor {
                file: non_blank(env.var("HUNTAWAY_RESTART_FILE")).map(PathBuf::from),
                pid,
            });
        let mut huntaway_env: Vec<(String, String)> = env
            .vars()
            .into_iter()
            .filter(|(k, _)| k.starts_with("HUNTAWAY_"))
            .collect();
        huntaway_env.sort();
        let exe_dir = exe
            .as_deref()
            .map(|e| e.parent().unwrap_or(Path::new("")).to_path_buf());
        let ui_dir = match (&flags.ui_dir, &build, &exe_dir) {
            (Some(d), _, _) => Some(absolute(&expand(d))),
            // A release serves its own UI, not the deployment's.
            (None, Some(_), Some(dir)) => Some(dir.join("ui")),
            _ => None,
        };
        let deployed = text("HUNTAWAY_COMMIT");
        let (version, commit) = match &build {
            None => (
                VERSION.to_owned(),
                pick_commit(None, deployed.as_deref(), false),
            ),
            Some(b) => (
                b.version.clone(),
                pick_commit(b.commit.as_deref(), deployed.as_deref(), true),
            ),
        };
        let bin = |given: &Option<String>, default: &str| {
            given
                .as_deref()
                .map(|b| expand(Path::new(b)).to_string_lossy().into_owned())
                .unwrap_or_else(|| default.to_owned())
        };
        let program = |name: &str, default: &str| match or_empty(name) {
            v if v.is_empty() => default.to_owned(),
            v => expand(Path::new(&v)).to_string_lossy().into_owned(),
        };
        let uid = unsafe { libc::getuid() };
        Ok(ServerConfig {
            host: non_blank(flags.host.clone()).unwrap_or_else(|| DEFAULT_HOST.to_owned()),
            port: flags.port,
            data_dir: absolute(&expand(
                &flags
                    .data_dir
                    .clone()
                    .unwrap_or_else(|| data_home.join("huntaway-effect")),
            )),
            ui_dir,
            skills_dir: if build.is_some() {
                exe_dir.as_ref().map(|d| d.join("skills"))
            } else {
                None
            },
            name: non_blank(flags.name.clone()),
            token: non_blank(flags.token.clone()),
            demo: flags.demo,
            open_token: flags.open_token,
            profiles,
            skip_db_backup: flags.skip_db_backup,
            version,
            commit,
            shim_bin: flags.shim_bin.as_deref().map(expand),
            claude_bin: bin(&flags.claude_bin, "claude"),
            gh_bin: bin(&flags.gh_bin, "gh"),
            path: or_empty("PATH"),
            cache_dir: if cache_home.starts_with('/') {
                PathBuf::from(cache_home)
            } else {
                home.join(".cache")
            },
            ssh_config: None,
            codex_bin: bin(&flags.codex_bin, "codex"),
            antigravity_bin: bin(&env.var("HUNTAWAY_ANTIGRAVITY_BIN"), "agy"),
            no_agents: flags.no_agents,
            exe: exe.clone(),
            tmp_dir: PathBuf::from(tmp_dir),
            task_tmp_root: None,
            hubs: flags
                .hub
                .as_deref()
                .map(|list| {
                    list.split(',')
                        .map(|u| u.trim().trim_end_matches('/').to_owned())
                        .filter(|u| !u.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            hub_token: flags.hub_token.clone(),
            no_discovery: flags.no_discovery,
            ssh_bin: env.var("HUNTAWAY_SSH_BIN").unwrap_or_else(|| "ssh".into()),
            source_dir,
            update_from,
            release_repo,
            release_api: text("HUNTAWAY_RELEASE_API")
                .unwrap_or_else(|| "https://api.github.com".into())
                .trim_end_matches('/')
                .to_owned(),
            platform: platform(),
            desktop_version: text("HUNTAWAY_DESKTOP_VERSION"),
            desktop_shell: text("HUNTAWAY_DESKTOP_SHELL"),
            desktop_install: text("HUNTAWAY_DESKTOP_INSTALL"),
            bundled_server: text("HUNTAWAY_BUNDLED_SERVER"),
            release: build.is_some(),
            supervisor,
            args: std::env::args().skip(1).collect(),
            huntaway_env,
            login_shell: text("SHELL").unwrap_or_else(|| "/bin/sh".into()),
            user: text("USER").or_else(|| text("LOGNAME")).unwrap_or_default(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
            config_home: text("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config")),
            runtime_dir: Some(
                text("XDG_RUNTIME_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}"))),
            ),
            asana_url: env
                .var("HUNTAWAY_ASANA_URL")
                .unwrap_or_else(|| "https://app.asana.com/api/1.0".into()),
            cua_driver: env
                .var("HUNTAWAY_CUA_DRIVER")
                .filter(|p| !p.is_empty())
                .map(|p| expand(Path::new(&p))),
            cua_release,
            docker_bin: program("HUNTAWAY_DOCKER", "docker"),
            tailcat_bin: program("HUNTAWAY_TAILCAT", "tailcat"),
            security_bin: program("HUNTAWAY_SECURITY", "/usr/bin/security"),
            spaces_image: match or_empty("HUNTAWAY_SPACES_IMAGE") {
                v if v.is_empty() => SPACES_IMAGE.to_owned(),
                v => v,
            },
            chrome_bin: match or_empty("HUNTAWAY_CHROME") {
                v if v.is_empty() => None,
                v => Some(expand(Path::new(&v))),
            },
            chrome_release,
            chrome_sandbox: env.var("HUNTAWAY_CHROME_SANDBOX").as_deref() != Some("0"),
            desktop_locked: env
                .var("HUNTAWAY_DESKTOP_LOCKED")
                .filter(|v| !v.is_empty())
                .map(|v| v == "1"),
            telemetry_url: flags.telemetry_url.clone(),
            own_telemetry_env: env.vars().iter().any(|(k, v)| {
                (k == "CLAUDE_CODE_ENABLE_TELEMETRY" || k.starts_with("OTEL_")) && !v.is_empty()
            }),
            claude_config_dir: env.var("CLAUDE_CONFIG_DIR").map(|d| expand(Path::new(&d))),
            codex_home: env.var("CODEX_HOME").map(|d| expand(Path::new(&d))),
            lag_log_ms,
            home,
        })
    }

    /// For tests (`ServerConfig.layerTest`): everything given, nothing of this machine's reached. The tasks' temp
    /// folders are in the data folder (`task-tmp`), which goes with the test.
    pub fn test(data_dir: impl Into<PathBuf>) -> ServerConfig {
        let d: PathBuf = data_dir.into();
        let under = |name: &str| d.join(name);
        let text = |name: &str| under(name).to_string_lossy().into_owned();
        ServerConfig {
            host: "127.0.0.1".into(),
            port: 0,
            ui_dir: None,
            skills_dir: Some(under("no-builtin-skills")),
            name: Some("test".into()),
            token: Some("test-token".into()),
            demo: false,
            open_token: false,
            profiles: vec![],
            skip_db_backup: false,
            version: VERSION.into(),
            commit: None,
            home: d.clone(),
            shim_bin: Some(PathBuf::from("/nonexistent/ia-shim")),
            claude_bin: text("no-claude-in-tests"),
            gh_bin: text("no-gh-in-tests"),
            path: std::env::var("PATH").unwrap_or_default(),
            cache_dir: under("cache"),
            ssh_config: Some(PathBuf::from("/dev/null")),
            codex_bin: text("no-codex-in-tests"),
            // HE-148: nor an image from this machine's Antigravity account.
            antigravity_bin: text("no-antigravity-in-tests"),
            no_agents: false,
            exe: None,
            tmp_dir: d.clone(),
            task_tmp_root: Some(under("task-tmp")),
            hubs: vec![],
            hub_token: None,
            no_discovery: true,
            ssh_bin: "ssh".into(),
            source_dir: None,
            update_from: None,
            release_repo: None,
            release_api: "http://127.0.0.1:1".into(),
            platform: "linux-x64".into(),
            desktop_version: None,
            desktop_shell: None,
            desktop_install: None,
            bundled_server: None,
            release: false,
            supervisor: None,
            args: vec!["serve".into()],
            huntaway_env: vec![],
            login_shell: "/bin/sh".into(),
            user: "test".into(),
            cwd: d.clone(),
            config_home: under("config"),
            runtime_dir: None,
            asana_url: "http://127.0.0.1:9/no-asana-in-tests".into(),
            cua_driver: Some(under("no-cua-driver-in-tests")),
            cua_release: Some(CuaReleaseConfig {
                version: "0.0.0-none".into(),
                url: "http://127.0.0.1:1/no-downloads-in-tests".into(),
                bytes: 1,
                sha256: "0".repeat(64),
            }),
            docker_bin: text("no-docker-in-tests"),
            tailcat_bin: text("no-tailcat-in-tests"),
            security_bin: text("no-security-in-tests"),
            spaces_image: SPACES_IMAGE.into(),
            chrome_bin: Some(under("no-chrome-in-tests")),
            chrome_release: None,
            chrome_sandbox: false,
            desktop_locked: Some(false),
            telemetry_url: None,
            own_telemetry_env: false,
            claude_config_dir: None,
            codex_home: None,
            lag_log_ms: 250.0,
            data_dir: d,
        }
    }

    /// The built UI to serve: the one given, else this checkout's `apps/web/dist` (the source checkout's, else the
    /// current folder's).
    pub fn ui_root(&self) -> PathBuf {
        match (&self.ui_dir, &self.source_dir) {
            (Some(d), _) => d.clone(),
            (None, Some(s)) => s.join("apps/web/dist"),
            (None, None) => this_checkout()
                .map(|c| c.join("apps/web/dist"))
                .unwrap_or_else(|| PathBuf::from("apps/web/dist")),
        }
    }

    /// The environment of an agent's run and of what the server starts for agents and projects, over the server's own
    /// (`agentEnv`): the variables to remove, `SERVE_ENV` and the supervisor's.
    pub fn agent_env(&self) -> Vec<(String, Option<String>)> {
        SERVE_ENV
            .iter()
            .chain(SUPERVISOR_ENV)
            .map(|name| ((*name).to_owned(), None))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn flags(args: &[&str]) -> ServeFlags {
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            flags: ServeFlags,
        }
        let mut all = vec!["huntaway-rs"];
        all.extend_from_slice(args);
        <Cli as clap::Parser>::try_parse_from(all).unwrap().flags
    }

    #[test]
    fn defaults_follow_the_environment() {
        let c = ServerConfig::from_flags_in(
            flags(&["--port", "0"]),
            &env(&[("HOME", "/h"), ("XDG_DATA_HOME", "/xdg"), ("TMPDIR", "/t/")]),
        )
        .unwrap();
        assert_eq!(c.host, "0.0.0.0");
        assert_eq!(c.data_dir, Path::new("/xdg/huntaway-effect"));
        assert_eq!(c.tmp_dir, Path::new("/t"));
        assert_eq!(c.cache_dir, Path::new("/h/.cache"));
        assert_eq!((c.claude_bin.as_str(), c.gh_bin.as_str()), ("claude", "gh"));
        assert_eq!(c.antigravity_bin, "agy");
        assert_eq!(c.lag_log_ms, 250.0);
        assert_eq!(c.release_api, "https://api.github.com");
        let d = ServerConfig::from_flags_in(flags(&[]), &env(&[("HOME", "/h")])).unwrap();
        assert_eq!(d.data_dir, Path::new("/h/.local/share/huntaway-effect"));
        assert_eq!(d.port, 7879);
    }

    #[test]
    fn paths_expand_tilde_and_lists_split() {
        let c = ServerConfig::from_flags_in(
            flags(&[
                "--data-dir",
                "~/board",
                "--profile",
                "work=~/.claude-work",
                "--profile",
                "bad",
                "--hub",
                "https://a/, https://b//,",
                "--gh-bin",
                "~/bin/gh",
            ]),
            &env(&[
                ("HOME", "/h"),
                ("HUNTAWAY_LAG_LOG_MS", "-3"),
                ("HUNTAWAY_ANTIGRAVITY_BIN", "~/bin/agy"),
            ]),
        )
        .unwrap();
        assert_eq!(c.data_dir, Path::new("/h/board"));
        assert_eq!(
            c.profiles,
            vec![("work".to_owned(), PathBuf::from("/h/.claude-work"))]
        );
        assert_eq!(c.hubs, ["https://a", "https://b"]);
        assert_eq!(c.gh_bin, "/h/bin/gh");
        assert_eq!(c.antigravity_bin, "/h/bin/agy");
        assert_eq!(c.lag_log_ms, 250.0);
    }

    #[test]
    fn release_updates_must_name_a_repository() {
        let bad = ServerConfig::from_flags_in(
            flags(&["--release-updates", "not a repo"]),
            &env(&[("HOME", "/h")]),
        );
        assert_eq!(
            bad.unwrap_err().0,
            "--release-updates \"not a repo\" isn't OWNER/REPO"
        );
        assert_eq!(
            owner_repo(" dire-kiwi/huntaway "),
            Some("dire-kiwi/huntaway".into())
        );
        assert_eq!(owner_repo("a/b/c"), None);
    }

    #[test]
    fn commits_come_from_the_release_then_the_deployment() {
        assert_eq!(
            pick_commit(Some(" abc "), Some("def"), true),
            Some("abc".into())
        );
        assert_eq!(pick_commit(None, Some("def"), true), None);
        assert_eq!(
            pick_commit(Some(""), Some(" def "), false),
            Some("def".into())
        );
        assert_eq!(pick_commit(None, None, false), None);
    }

    #[test]
    fn agents_get_no_serve_variables() {
        let removed: Vec<String> = ServerConfig::test("/d")
            .agent_env()
            .into_iter()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k)
            .collect();
        assert!(removed.contains(&"HUNTAWAY_DATA_DIR".to_owned()));
        assert!(removed.contains(&"HUNTAWAY_SUPERVISOR_PID".to_owned()));
        assert!(!removed.contains(&"PATH".to_owned()));
    }
}
