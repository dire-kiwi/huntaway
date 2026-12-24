//! What a server is started with: `serve`'s flags, each with a variable for it, and what else its environment says.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use super::text::some;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SPACES_IMAGE: &str = "ghcr.io/trycua/linux:24.04";
pub const DEFAULT_PORT: u16 = 7879;

pub struct Flag {
    pub name: &'static str,
    pub env: &'static str,
    /// Whether it takes a value, or is on or off.
    pub value: bool,
    pub about: &'static str,
}
const fn text(name: &'static str, env: &'static str, about: &'static str) -> Flag {
    Flag { name, env, value: true, about }
}
const fn switch(name: &'static str, env: &'static str, about: &'static str) -> Flag {
    Flag { name, env, value: false, about }
}

pub const SERVE: &[Flag] = &[
    text("host", "HUNTAWAY_HOST", "Address to listen on (default 0.0.0.0)"),
    text("port", "HUNTAWAY_PORT", "Port to listen on (0 picks a free one; default 7879)"),
    text("data-dir", "HUNTAWAY_DATA_DIR", "The board's data folder (default ~/.local/share/huntaway-effect)"),
    text("ui-dir", "HUNTAWAY_UI_DIR", "The built web UI to serve (default apps/web/dist of this checkout)"),
    text("name", "HUNTAWAY_NAME", "This host's name"),
    text("token", "HUNTAWAY_TOKEN", "The board token (default: the data folder's auth_token, made on first start)"),
    switch("demo", "HUNTAWAY_DEMO", "Seed a Default profile with a Demo project on a board with no profiles"),
    switch("open-token", "HUNTAWAY_OPEN_TOKEN", "Give the token to any browser that asks (previews and test servers)"),
    text("profile", "", "NAME=DIR: make sure a profile of that name exists, on that Claude config folder (repeatable)"),
    switch("skip-db-backup", "HUNTAWAY_SKIP_DB_BACKUP", "Start even when the database cannot be backed up before migrating"),
    text("shim-bin", "HUNTAWAY_SHIM_BIN", "The ia-shim binary agents run under (default: beside this program, else on PATH)"),
    text("claude-bin", "HUNTAWAY_CLAUDE_BIN", "The Claude Code program agents' runs start (default claude, on PATH)"),
    text("gh-bin", "HUNTAWAY_GH_BIN", "The GitHub CLI the gh tools and the board's own GitHub calls run (default gh, on PATH)"),
    text("codex-bin", "HUNTAWAY_CODEX_BIN", "The Codex program Codex runs and queries start (default codex, on PATH)"),
    switch("no-agents", "HUNTAWAY_NO_AGENTS", "Run no agent at all (test servers)"),
    text("hub", "HUNTAWAY_HUB", "URL[,URL]: hubs to dial in to as one of their hosts (with --hub-token)"),
    text("hub-token", "HUNTAWAY_HUB_TOKEN", "The hub token of the hubs given with --hub"),
    switch("no-discovery", "HUNTAWAY_NO_DISCOVERY", "Neither answer nor send mDNS queries for other hosts (test servers)"),
    text("source-dir", "HUNTAWAY_SOURCE_DIR", "The source checkout to rebuild from (default: the checkout this server runs from, if any)"),
    text("update-from", "HUNTAWAY_UPDATE_FROM", "URL of a deployment of the board whose commit this host offers to update to"),
    text("release-updates", "HUNTAWAY_RELEASE_UPDATES", "OWNER/REPO: update from that GitHub repository's releases"),
    text(
        "telemetry-url",
        "HUNTAWAY_TELEMETRY_URL",
        "The ClickHouse telemetry goes to while the host's settings have none (http://USER:PASSWORD@HOST:8123/DATABASE)",
    ),
];

/// The server's own variables: what it runs doesn't inherit them, so that a server started by an agent isn't this one.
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
    "HUNTAWAY_TOOK_OVER",
];

#[derive(Clone, Debug, Deserialize)]
pub struct CuaRelease {
    pub version: String,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Clone, Debug, Deserialize)]
pub struct ChromeRelease {
    pub version: String,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
    pub program: String,
}

#[derive(Clone, Debug, Default)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub data_dir: String,
    pub ui_dir: Option<String>,
    pub skills_dir: Option<String>,
    pub name: Option<String>,
    pub token: Option<String>,
    pub demo: bool,
    pub open_token: bool,
    /// Profiles to make sure of: a name and its Claude config folder.
    pub profiles: Vec<(String, String)>,
    pub skip_db_backup: bool,
    pub version: String,
    pub commit: Option<String>,
    pub home: String,
    pub path: String,
    pub cache_dir: String,
    pub config_home: String,
    pub runtime_dir: Option<String>,
    /// What the system's own paths are under, for tests: nothing otherwise.
    pub system_root: String,
    pub tmp_dir: String,
    pub user: String,
    pub cwd: String,
    pub login_shell: String,
    pub shim_bin: Option<String>,
    /// Where the tasks' temp folders go, for tests: the system's temp folder otherwise.
    pub task_tmp_root: Option<String>,
    /// More of the environment of agents, git and the like, for tests.
    pub more_env: Vec<(String, String)>,
    /// The time zone of schedules, for tests: the system's otherwise.
    pub time_zone: Option<jiff::tz::TimeZone>,
    pub claude_bin: String,
    pub gh_bin: String,
    pub codex_bin: String,
    pub antigravity_bin: String,
    pub node_bin: String,
    /// The program that runs the plugins, for Node (`apps/server/src/plugin-host.ts`).
    pub plugin_host: Option<String>,
    pub no_agents: bool,
    /// This program, which agents' hooks and helpers run too.
    pub exe: String,
    pub hubs: Vec<String>,
    pub hub_token: Option<String>,
    pub no_discovery: bool,
    pub ssh_bin: String,
    pub source_dir: Option<String>,
    pub update_from: Option<String>,
    pub release_repo: Option<String>,
    pub release_api: String,
    /// It runs from a release, rather than a checkout.
    pub release: bool,
    pub platform: String,
    pub desktop_version: Option<String>,
    pub desktop_shell: Option<String>,
    pub desktop_install: Option<String>,
    pub bundled_server: Option<String>,
    /// What it was started with, to start it again.
    pub args: Vec<String>,
    pub huntaway_env: Vec<(String, String)>,
    pub asana_url: String,
    pub cua_driver: Option<String>,
    pub cua_release: Option<CuaRelease>,
    pub docker_bin: String,
    pub tailcat_bin: String,
    pub security_bin: String,
    pub spaces_image: String,
    pub chrome_bin: Option<String>,
    pub chrome_release: Option<ChromeRelease>,
    pub chrome_sandbox: bool,
    pub desktop_locked: Option<bool>,
    pub telemetry_url: Option<String>,
    pub own_telemetry_env: bool,
    /// From how many milliseconds being held up is worth a line in the log.
    pub lag_log_ms: f64,
    pub claude_config_dir: Option<String>,
    pub codex_home: Option<String>,
}

/// A command line read against its flags: the last of each that was given, and what isn't a flag.
#[derive(Debug, Default)]
pub struct Args {
    given: BTreeMap<&'static str, Vec<String>>,
    pub rest: Vec<String>,
}

impl Args {
    pub fn read(flags: &'static [Flag], args: &[String]) -> Result<Self, String> {
        let mut out = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let Some(name) = arg.strip_prefix("--") else {
                out.rest.push(arg.clone());
                continue;
            };
            if name.is_empty() {
                out.rest.extend(args.by_ref().cloned());
                break;
            }
            let (name, given) = name.split_once('=').map_or((name, None), |(n, v)| (n, Some(v.to_owned())));
            let (name, off) = match name.strip_prefix("no-") {
                Some(rest) if !flags.iter().any(|f| f.name == name) => (rest, true),
                _ => (name, false),
            };
            let Some(flag) = flags.iter().find(|f| f.name == name) else { return Err(format!("no such flag: --{name}")) };
            let value = match (flag.value, given) {
                (true, Some(value)) => value,
                (true, None) => args.next().cloned().ok_or_else(|| format!("--{name} needs a value"))?,
                (false, given) => (given.is_none_or(|v| truth(&v)) != off).to_string(),
            };
            out.given.entry(flag.name).or_default().push(value);
        }
        Ok(out)
    }

    pub fn text(&self, flag: &str, env: &dyn Fn(&str) -> Option<String>, flags: &[Flag]) -> Option<String> {
        let own = self.given.get(flag).and_then(|v| v.last().cloned());
        own.or_else(|| flags.iter().find(|f| f.name == flag && !f.env.is_empty()).and_then(|f| env(f.env)))
    }
    pub fn all(&self, flag: &str) -> &[String] {
        self.given.get(flag).map_or(&[], Vec::as_slice)
    }
    pub fn is_on(&self, flag: &str, env: &dyn Fn(&str) -> Option<String>, flags: &[Flag]) -> bool {
        self.text(flag, env, flags).is_some_and(|v| truth(&v))
    }
}

fn truth(word: &str) -> bool {
    matches!(word.to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on" | "y")
}

#[derive(Deserialize)]
struct Build {
    version: String,
    commit: Option<String>,
}

pub fn owner_repo(repo: &str) -> Option<String> {
    let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c));
    repo.trim().split_once('/').filter(|(a, b)| word(a) && word(b)).map(|_| repo.trim().to_owned())
}

fn untrailed(url: &str) -> Option<String> {
    some(url.trim().trim_end_matches('/'))
}

/// `~` for the home folder.
pub fn expand(path: &str, home: &str) -> String {
    match path.strip_prefix('~') {
        Some("") => home.to_owned(),
        Some(rest) if rest.starts_with('/') => format!("{home}{rest}"),
        _ => path.to_owned(),
    }
}

pub fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

impl Config {
    pub fn read(args: &Args, raw: &[String], env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        let set = |name: &str| env(name).and_then(|v| some(&v));
        let flag = |name: &str| args.text(name, env, SERVE);
        let on = |name: &str| args.is_on(name, env, SERVE);
        let home = env("HOME").unwrap_or_else(|| "/".into());
        let path_of = |v: Option<String>| v.map(|p| expand(&p, &home));
        let bin = |name: &str, or: &str| path_of(flag(name)).unwrap_or_else(|| or.to_owned());
        let data_home = env("XDG_DATA_HOME").unwrap_or_else(|| format!("{home}/.local/share"));
        let exe = std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let exe_dir = Path::new(&exe).parent().unwrap_or(Path::new("/")).to_path_buf();
        let build: Option<Build> = match std::fs::read_to_string(exe_dir.join("build.json")) {
            Ok(text) => Some(serde_json::from_str(&text).map_err(|e| format!("can't read the build.json beside {exe}: {e}"))?),
            Err(_) => None,
        };
        let port = match flag("port") {
            Some(text) => text.trim().parse().map_err(|_| format!("--port {text} isn't a port"))?,
            None => DEFAULT_PORT,
        };
        let checkout = path_of(flag("source-dir")).or_else(|| if build.is_none() { this_checkout(&exe) } else { None });
        let source_dir =
            checkout.and_then(|d| Path::new(&d).canonicalize().ok()).filter(|d| d.join("Cargo.toml").is_file() && d.join("apps/web/package.json").is_file());
        let release_repo = match flag("release-updates").and_then(|r| some(&r)) {
            Some(repo) => Some(owner_repo(&repo).ok_or_else(|| format!("--release-updates \"{repo}\" isn't OWNER/REPO"))?),
            None => None,
        };
        let deployed = set("HUNTAWAY_COMMIT");
        let near = |name: &str| build.is_some().then(|| exe_dir.join(name).to_string_lossy().into_owned());
        let tmp = env("TMPDIR").unwrap_or_else(|| "/tmp".into());
        let huntaway_env = {
            let mut all: Vec<_> = std::env::vars().filter(|(k, _)| k.starts_with("HUNTAWAY_")).collect();
            all.sort();
            all
        };
        Ok(Self {
            host: flag("host").unwrap_or_else(|| "0.0.0.0".into()),
            port,
            data_dir: path_of(flag("data-dir")).unwrap_or_else(|| format!("{data_home}/huntaway-effect")),
            ui_dir: path_of(flag("ui-dir")).or_else(|| near("ui")),
            skills_dir: near("skills"),
            name: flag("name"),
            token: flag("token"),
            demo: on("demo"),
            open_token: on("open-token"),
            profiles: args
                .all("profile")
                .iter()
                .filter_map(|pair| pair.split_once('=').filter(|(name, _)| !name.is_empty()).map(|(name, dir)| (name.to_owned(), expand(dir, &home))))
                .collect(),
            skip_db_backup: on("skip-db-backup") || set("HUNTAWAY_SKIP_DB_BACKUP_ONCE").is_some(),
            version: build.as_ref().map_or_else(|| VERSION.to_owned(), |b| b.version.clone()),
            commit: match &build {
                Some(build) => build.commit.as_deref().and_then(some),
                None => deployed,
            },
            path: env("PATH").unwrap_or_default(),
            cache_dir: env("XDG_CACHE_HOME").filter(|d| d.starts_with('/')).unwrap_or_else(|| format!("{home}/.cache")),
            config_home: set("XDG_CONFIG_HOME").unwrap_or_else(|| format!("{home}/.config")),
            // SAFETY: a plain system call that can't fail.
            runtime_dir: set("XDG_RUNTIME_DIR").or_else(|| Some(format!("/run/user/{}", unsafe { libc::getuid() }))),
            system_root: String::new(),
            tmp_dir: if tmp.len() > 1 { tmp.trim_end_matches('/').to_owned() } else { tmp },
            user: set("USER").unwrap_or_else(|| "user".into()),
            cwd: std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
            login_shell: set("SHELL").unwrap_or_else(|| "/bin/sh".into()),
            shim_bin: path_of(flag("shim-bin")),
            task_tmp_root: None,
            more_env: vec![],
            time_zone: None,
            claude_bin: bin("claude-bin", "claude"),
            gh_bin: bin("gh-bin", "gh"),
            codex_bin: bin("codex-bin", "codex"),
            antigravity_bin: path_of(set("HUNTAWAY_ANTIGRAVITY_BIN")).unwrap_or_else(|| "agy".into()),
            node_bin: path_of(set("HUNTAWAY_NODE")).unwrap_or_else(|| "node".into()),
            plugin_host: path_of(set("HUNTAWAY_PLUGIN_HOST"))
                .or_else(|| near("plugin-host.js"))
                .or_else(|| source_dir.as_ref().map(|d| d.join("apps/server/src/plugin-host.ts").to_string_lossy().into_owned())),
            no_agents: on("no-agents"),
            exe,
            hubs: flag("hub").iter().flat_map(|l| l.split(',')).filter_map(untrailed).collect(),
            hub_token: flag("hub-token"),
            no_discovery: on("no-discovery"),
            ssh_bin: set("HUNTAWAY_SSH_BIN").unwrap_or_else(|| "ssh".into()),
            source_dir: source_dir.map(|d| d.to_string_lossy().into_owned()),
            update_from: flag("update-from").as_deref().and_then(untrailed),
            release_repo,
            release_api: set("HUNTAWAY_RELEASE_API").as_deref().and_then(untrailed).unwrap_or_else(|| "https://api.github.com".into()),
            release: build.is_some(),
            platform: platform(),
            desktop_version: set("HUNTAWAY_DESKTOP_VERSION"),
            desktop_shell: set("HUNTAWAY_DESKTOP_SHELL"),
            desktop_install: set("HUNTAWAY_DESKTOP_INSTALL"),
            bundled_server: set("HUNTAWAY_BUNDLED_SERVER"),
            args: raw.to_vec(),
            huntaway_env,
            asana_url: env("HUNTAWAY_ASANA_URL").unwrap_or_else(|| "https://app.asana.com/api/1.0".into()),
            cua_driver: path_of(set("HUNTAWAY_CUA_DRIVER")),
            cua_release: set("HUNTAWAY_CUA_DRIVER_RELEASE").and_then(|t| serde_json::from_str(&t).ok()),
            docker_bin: path_of(set("HUNTAWAY_DOCKER")).unwrap_or_else(|| "docker".into()),
            tailcat_bin: path_of(set("HUNTAWAY_TAILCAT")).unwrap_or_else(|| "tailcat".into()),
            security_bin: path_of(set("HUNTAWAY_SECURITY")).unwrap_or_else(|| "/usr/bin/security".into()),
            spaces_image: set("HUNTAWAY_SPACES_IMAGE").unwrap_or_else(|| SPACES_IMAGE.into()),
            chrome_bin: path_of(set("HUNTAWAY_CHROME")),
            chrome_release: set("HUNTAWAY_CHROME_RELEASE").and_then(|t| serde_json::from_str(&t).ok()),
            chrome_sandbox: env("HUNTAWAY_CHROME_SANDBOX").is_none_or(|v| v != "0"),
            desktop_locked: set("HUNTAWAY_DESKTOP_LOCKED").map(|v| v == "1"),
            telemetry_url: flag("telemetry-url"),
            own_telemetry_env: std::env::vars().any(|(k, v)| (k == "CLAUDE_CODE_ENABLE_TELEMETRY" || k.starts_with("OTEL_")) && !v.is_empty()),
            lag_log_ms: set("HUNTAWAY_LAG_LOG_MS").and_then(|v| v.parse().ok()).filter(|ms: &f64| *ms >= 0.0).unwrap_or(250.0),
            claude_config_dir: path_of(env("CLAUDE_CONFIG_DIR")),
            codex_home: path_of(env("CODEX_HOME")),
            home,
        })
    }

    /// A path of the user's, with their home in it.
    pub fn expand(&self, path: &str) -> String {
        expand(path, &self.home)
    }
    /// What an agent, git and the like don't get of this server's environment, which is about this server alone.
    pub fn agent_env(&self) -> Vec<(String, Option<String>)> {
        let own = SERVE_ENV.iter().map(|name| ((*name).to_owned(), None));
        own.chain(self.more_env.iter().map(|(name, value)| (name.clone(), Some(value.clone())))).collect()
    }
    /// Whether only this computer reaches it.
    pub fn is_loopback(&self) -> bool {
        self.host.starts_with("127.") || self.host == "localhost" || self.host == "::1"
    }
}

/// The checkout this program was built in, when it still runs from its `target` folder.
fn this_checkout(exe: &str) -> Option<String> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let root = Path::new(root).canonicalize().ok()?;
    Path::new(exe).starts_with(&root).then(|| root.to_string_lossy().into_owned())
}

/// As a release's packages are named: `linux-x64`, `mac-arm64`.
fn platform() -> String {
    let os = if cfg!(target_os = "macos") { "mac" } else { std::env::consts::OS };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str], env: &[(&str, &str)]) -> Result<Config, String> {
        let raw: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let env: BTreeMap<String, String> = env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        Config::read(&Args::read(SERVE, &raw)?, &raw, &|name| env.get(name).cloned())
    }

    #[test]
    fn a_flag_wins_over_its_variable() {
        let env = [("HOME", "/home/me"), ("HUNTAWAY_PORT", "12"), ("HUNTAWAY_NO_AGENTS", "true"), ("HUNTAWAY_NAME", "here")];
        let c = read(&["--port=0", "--data-dir", "~/board", "--profile", "me=~/.claude", "--hub", "http://a/, http://b"], &env).unwrap();
        assert_eq!((c.port, c.data_dir.as_str(), c.no_agents, c.name.as_deref()), (0, "/home/me/board", true, Some("here")));
        assert_eq!(c.profiles, [("me".into(), "/home/me/.claude".into())]);
        assert_eq!(c.hubs, ["http://a", "http://b"]);
        assert_eq!(c.host, "0.0.0.0");
        assert!(!read(&["--no-open-token"], &[("HUNTAWAY_OPEN_TOKEN", "1")]).unwrap().open_token);
    }

    #[test]
    fn what_it_does_not_know_is_refused() {
        assert_eq!(read(&["--ports", "1"], &[]).unwrap_err(), "no such flag: --ports");
        assert_eq!(read(&["--port", "x"], &[]).unwrap_err(), "--port x isn't a port");
        assert_eq!(read(&["--release-updates", "nope"], &[]).unwrap_err(), "--release-updates \"nope\" isn't OWNER/REPO");
    }
}
