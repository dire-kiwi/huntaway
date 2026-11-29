//! `serve`'s flags, each with its `HUNTAWAY_*` variable as a fallback, as the TS server takes them
//! (apps/server/src/platform/ServerConfig.ts `serveFlags`). Flags for what this server doesn't do yet (agents, hubs,
//! updates, telemetry) are taken and ignored, so that the same command line starts either server.

use std::path::{Path, PathBuf};

use clap::{ArgAction, Args};

/// The version `--version` and `/api/health` give: the TS server's (`VERSION` in ServerConfig.ts), as the two are one
/// board.
pub const VERSION: &str = "0.1.0";

#[derive(Debug, Clone, Args)]
pub struct ServeFlags {
    /// Address to listen on (default 0.0.0.0)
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
    /// Give the token to any browser that asks (previews and test servers)
    #[arg(long, env = "HUNTAWAY_OPEN_TOKEN", action = ArgAction::SetTrue)]
    pub open_token: bool,
    /// Run no agent at all (this server runs none yet either way)
    #[arg(long, env = "HUNTAWAY_NO_AGENTS", action = ArgAction::SetTrue)]
    pub no_agents: bool,
    /// The source checkout (default: the checkout this binary was built in, if any)
    #[arg(long, env = "HUNTAWAY_SOURCE_DIR")]
    pub source_dir: Option<PathBuf>,

    // Taken for the TS server's command line, not used yet.
    #[arg(long, env = "HUNTAWAY_DEMO", action = ArgAction::SetTrue, hide = true)]
    pub demo: bool,
    #[arg(long = "profile", hide = true)]
    pub profiles: Vec<String>,
    #[arg(long, env = "HUNTAWAY_SKIP_DB_BACKUP", action = ArgAction::SetTrue, hide = true)]
    pub skip_db_backup: bool,
    #[arg(long, env = "HUNTAWAY_SHIM_BIN", hide = true)]
    pub shim_bin: Option<String>,
    #[arg(long, env = "HUNTAWAY_CLAUDE_BIN", hide = true)]
    pub claude_bin: Option<String>,
    #[arg(long, env = "HUNTAWAY_GH_BIN", hide = true)]
    pub gh_bin: Option<String>,
    #[arg(long, env = "HUNTAWAY_CODEX_BIN", hide = true)]
    pub codex_bin: Option<String>,
    #[arg(long, env = "HUNTAWAY_HUB", hide = true)]
    pub hub: Option<String>,
    #[arg(long, env = "HUNTAWAY_HUB_TOKEN", hide = true, hide_env_values = true)]
    pub hub_token: Option<String>,
    #[arg(long, env = "HUNTAWAY_NO_DISCOVERY", action = ArgAction::SetTrue, hide = true)]
    pub no_discovery: bool,
    #[arg(long, env = "HUNTAWAY_UPDATE_FROM", hide = true)]
    pub update_from: Option<String>,
    #[arg(long, env = "HUNTAWAY_RELEASE_UPDATES", hide = true)]
    pub release_updates: Option<String>,
    #[arg(long, env = "HUNTAWAY_TELEMETRY_URL", hide = true)]
    pub telemetry_url: Option<String>,
}

/// The server's configuration, the flags resolved.
#[derive(Debug, Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    /// Absolute, symbolic links resolved.
    pub data_dir: PathBuf,
    /// The built UI's folder, if there is one to serve.
    pub ui_dir: PathBuf,
    pub name: Option<String>,
    pub token: Option<String>,
    pub open_token: bool,
    pub source_dir: Option<PathBuf>,
    pub home: Option<PathBuf>,
}

impl Config {
    pub fn from_flags(flags: ServeFlags) -> Result<Config, String> {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from);
        let expand = |p: PathBuf| -> PathBuf {
            match (p.strip_prefix("~"), &home) {
                (Ok(rest), Some(home)) => home.join(rest),
                _ => p,
            }
        };
        let data_dir = match flags.data_dir {
            Some(d) => expand(d),
            None => home
                .as_ref()
                .ok_or("no data folder: give --data-dir (HOME is not set)")?
                .join(".local/share/huntaway-effect"),
        };
        let data_dir = absolute(&data_dir);
        std::fs::create_dir_all(&data_dir)
            .map_err(|e| format!("can't make the data folder {}: {e}", data_dir.display()))?;
        let data_dir = std::fs::canonicalize(&data_dir).unwrap_or(data_dir);
        let source_dir = flags
            .source_dir
            .map(expand)
            .map(|d| absolute(&d))
            .or_else(this_checkout);
        let ui_dir = match flags.ui_dir {
            Some(d) => absolute(&expand(d)),
            None => source_dir
                .as_ref()
                .map(|s| s.join("apps/web/dist"))
                .unwrap_or_else(|| PathBuf::from("apps/web/dist")),
        };
        Ok(Config {
            host: flags
                .host
                .filter(|h| !h.trim().is_empty())
                .unwrap_or_else(|| "0.0.0.0".into()),
            port: flags.port,
            data_dir,
            ui_dir,
            name: flags.name.filter(|n| !n.trim().is_empty()),
            token: flags.token.filter(|t| !t.trim().is_empty()),
            open_token: flags.open_token,
            source_dir,
            home,
        })
    }
}

fn absolute(p: &Path) -> PathBuf {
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
fn this_checkout() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    exe.ancestors()
        .skip(1)
        .find(|d| d.join("Cargo.toml").is_file() && d.join("apps/web").is_dir())
        .map(Path::to_path_buf)
}
