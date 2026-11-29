//! `huntaway-rs`'s command line (apps/server/src/bin.ts; docs/plan/06-server.md, The CLI): the same commands, flags,
//! help, refusals and exit codes as `huntaway` (R9.3). The parsing and the help are effect/cli's ([`parse`], [`help`]);
//! the commands are `serve` (main.rs), `token`, `rpc` ([`rpc`]), `ssh-host` ([`ssh_host`]), `install-service`
//! ([`install_service`]), `telemetry` (`telemetry_cli`), `google-auth` ([`google_auth`]) and `import-legacy`, which isn't
//! ported (docs/plan/rust/05-risks-and-open.md, Q9) and says so. `methods` and `seed` are the Rust server's own, and
//! unlisted.

pub mod google_auth;
pub mod help;
pub mod install_service;
pub mod parse;
pub mod rpc;
pub mod ssh_host;

use std::io::Write;
use std::path::PathBuf;

use huntaway_platform::config::{ServeFlags, VERSION};
use parse::{ArgSpec, CliError, CommandSpec, FlagSpec, Parsed, Ty, Values};

/// `serve`'s flags (`serveFlags`), in their order.
pub fn serve_flags() -> Vec<FlagSpec> {
    use Ty::*;
    vec![
        FlagSpec::new("host", Str, "Address to listen on (default 0.0.0.0; 127.0.0.1 for a read-only rehearsal)").env("HUNTAWAY_HOST"),
        FlagSpec::new("port", Int, "Port to listen on (0 picks a free one)").env("HUNTAWAY_PORT"),
        FlagSpec::new("data-dir", Str, "The board's data folder (default ~/.local/share/huntaway-effect)").env("HUNTAWAY_DATA_DIR"),
        FlagSpec::new("ui-dir", Str, "The built web UI to serve (default apps/web/dist of this checkout)").env("HUNTAWAY_UI_DIR"),
        FlagSpec::new("name", Str, "This host's name").env("HUNTAWAY_NAME"),
        FlagSpec::new("token", Str, "The board token (default: the data folder's auth_token, made on first start)").env("HUNTAWAY_TOKEN"),
        FlagSpec::new("demo", Bool, "Seed a Default profile with a Demo project on a board with no profiles").env("HUNTAWAY_DEMO"),
        FlagSpec::new("open-token", Bool, "Give the token to any browser that asks (previews and test servers)").env("HUNTAWAY_OPEN_TOKEN"),
        FlagSpec::new("profile", Str, "NAME=DIR: make sure a profile of that name exists, on that Claude config folder (repeatable)").many(),
        FlagSpec::new("skip-db-backup", Bool, "Start even when the database cannot be backed up before migrating").env("HUNTAWAY_SKIP_DB_BACKUP"),
        FlagSpec::new("shim-bin", Str, "The ia-shim binary agents run under (default: the checkout's target/{release,debug}, else beside bin/huntaway)").env("HUNTAWAY_SHIM_BIN"),
        FlagSpec::new("claude-bin", Str, "The Claude Code program agents' runs start (default claude, on PATH)").env("HUNTAWAY_CLAUDE_BIN"),
        FlagSpec::new("gh-bin", Str, "The GitHub CLI the gh tools and the board's own GitHub calls run (default gh, on PATH)").env("HUNTAWAY_GH_BIN"),
        FlagSpec::new("codex-bin", Str, "The Codex program Codex runs and queries start (default codex, on PATH)").env("HUNTAWAY_CODEX_BIN"),
        FlagSpec::new("no-agents", Bool, "Run no agent at all (test servers)").env("HUNTAWAY_NO_AGENTS"),
        FlagSpec::new("hub", Str, "URL[,URL]: hubs to dial in to as one of their hosts (with --hub-token)").env("HUNTAWAY_HUB"),
        FlagSpec::new("hub-token", Str, "The hub token of the hubs given with --hub").env("HUNTAWAY_HUB_TOKEN"),
        FlagSpec::new("no-discovery", Bool, "Neither answer nor send mDNS queries for other hosts (test servers)").env("HUNTAWAY_NO_DISCOVERY"),
        FlagSpec::new("source-dir", Str, "The source checkout to rebuild from (default: the checkout this server runs from, if any)").env("HUNTAWAY_SOURCE_DIR"),
        FlagSpec::new("update-from", Str, "URL of a deployment of the board whose commit this host offers to update to").env("HUNTAWAY_UPDATE_FROM"),
        FlagSpec::new("release-updates", Str, "OWNER/REPO: update from that GitHub repository's releases").env("HUNTAWAY_RELEASE_UPDATES"),
        FlagSpec::new("telemetry-url", Str, "The ClickHouse telemetry goes to while the host's settings have none (http://USER:PASSWORD@HOST:8123/DATABASE)").env("HUNTAWAY_TELEMETRY_URL"),
    ]
}

fn command(name: &'static str, description: &'static str, flags: Vec<FlagSpec>) -> CommandSpec {
    CommandSpec {
        name,
        description,
        flags,
        args: vec![],
        subcommands: vec![],
        unlisted: false,
    }
}

/// The commands, as `bin.ts` makes them.
pub fn spec() -> CommandSpec {
    use Ty::*;
    let data_dir = || {
        FlagSpec::new(
            "data-dir",
            Str,
            "The board's data folder (default ~/.local/share/huntaway-effect)",
        )
        .env("HUNTAWAY_DATA_DIR")
    };
    let telemetry_url = || {
        FlagSpec::new("url", Str, "ClickHouse: http://USER[:PASSWORD]@HOST:8123[/DATABASE] (default $HUNTAWAY_TELEMETRY_URL)")
            .env("HUNTAWAY_TELEMETRY_URL")
    };
    let mut rpc = command(
        "rpc",
        "Call a test server's RPC over HTTP and print the result as JSON (exit 1 with the tagged error on stderr; 2 for a bad method or payload)",
        vec![
            FlagSpec::new(
                "env",
                Str,
                "scripts/test-server.sh's env file or data dir (default $HUNTAWAY_TEST_ENV, then .huntaway-test-env)",
            ),
            FlagSpec::new("list", Bool, "Print the method names"),
        ],
    );
    rpc.args = vec![
        ArgSpec {
            name: "method",
            description: "The method, as `huntaway rpc --list` names it (host.info)",
            optional: true,
        },
        ArgSpec {
            name: "json",
            description: "Its payload as JSON (default none, or {})",
            optional: true,
        },
    ];
    let mut telemetry = command(
        "telemetry",
        "Set up and check the ClickHouse telemetry goes to (a password left out of --url is read from HUNTAWAY_TELEMETRY_PASSWORD)",
        vec![],
    );
    telemetry.subcommands = vec![
        command(
            "init",
            "Create the database (default huntaway) and its tables, or bring them up to date: give it a login that can, such as an admin's",
            vec![telemetry_url()],
        ),
        command(
            "test",
            "Check that a login can insert into the tables, as a host's writer must",
            vec![telemetry_url()],
        ),
        command(
            "backfill",
            "Send this host's history from before telemetry was turned on, for the profiles that send",
            vec![
                FlagSpec::new(
                    "data-dir",
                    Str,
                    "The board's data folder (default $HUNTAWAY_DATA_DIR, else ~/.local/share/huntaway-effect)",
                ),
                telemetry_url(),
                FlagSpec::new(
                    "dry-run",
                    Bool,
                    "Count what would be sent, and send nothing",
                ),
            ],
        ),
    ];
    let mut methods = command(
        "methods",
        "Print the contract's RPC methods: tag, scope, and whether this server serves it or answers Unavailable",
        vec![],
    );
    methods.unlisted = true;
    let mut seed = command(
        "seed",
        "Make the test board of `scripts/test-server.sh --seed` in a data folder no server runs on",
        vec![
            FlagSpec::new("data-dir", Str, "The data folder").required(),
            FlagSpec::new(
                "repo",
                Str,
                "The project's folder (made a repository with a first commit if it isn't there)",
            )
            .required(),
            FlagSpec::new("config-dir", Str, "The agent config's Claude config folder").required(),
            FlagSpec::new("model", Str, "The profile's default model"),
        ],
    );
    seed.unlisted = true;
    let mut root = command(
        "huntaway",
        "Huntaway: a kanban board for orchestrating Claude Code and Codex agents",
        serve_flags(),
    );
    root.subcommands = vec![
        command(
            "serve",
            "Run the board's server (the default)",
            serve_flags(),
        ),
        command(
            "token",
            "Print the board token (or, with --hub, the hub token)",
            vec![
                data_dir(),
                FlagSpec::new("hub", Bool, "Print the hub token instead"),
            ],
        ),
        rpc,
        command(
            "import-legacy",
            "Import an old Huntaway board's data folder into a new one (docs/guide/switching.md)",
            vec![
                FlagSpec::new(
                    "from",
                    Str,
                    "The old server's data folder (e.g. ~/.local/share/issue-agent); only read",
                )
                .required(),
                data_dir(),
                FlagSpec::new(
                    "check",
                    Bool,
                    "Check the import against the old database and exit 1 if the report has a failure; on a folder already imported, check it alone",
                ),
                FlagSpec::new(
                    "force",
                    Bool,
                    "Record live runs as interrupted instead of refusing",
                ),
                FlagSpec::new(
                    "rehearsal",
                    Bool,
                    "Beside a running old server: a board with no identity or credentials of the old host's, which only a read-only server opens",
                ),
                FlagSpec::new(
                    "replace",
                    Bool,
                    "The new folder has a board already, to be replaced: with its server stopped, set it aside under replaced-<time>/ in that folder and import in its place",
                ),
                FlagSpec::new(
                    "db",
                    Str,
                    "Which old database file, when the old folder has more than one",
                ),
            ],
        ),
        command(
            "ssh-host",
            "The forced command for a hub's SSH key: print this machine's host and its token",
            vec![
                FlagSpec::new("port", Int, "The port the host listens on here"),
                FlagSpec::new(
                    "data-dir",
                    Str,
                    "Its data folder (default ~/.local/share/huntaway-effect)",
                ),
            ],
        ),
        command(
            "install-service",
            "Run `huntaway serve [serve flags…]` as a systemd user service, started at boot",
            serve_flags(),
        ),
        telemetry,
        command(
            "google-auth",
            "Sign in to Google for the assistant's Google server (Gmail, Calendar, Drive), on a headless host",
            vec![
                FlagSpec::new(
                    "client-secret",
                    Str,
                    "The OAuth client's JSON, downloaded from Google Cloud (a Desktop app client)",
                ),
                FlagSpec::new(
                    "credentials-dir",
                    Str,
                    "Where to keep the credentials (workspace-mcp's WORKSPACE_MCP_CREDENTIALS_DIR)",
                ),
                FlagSpec::new("port", Int, "The port to listen on (default 8765)"),
            ],
        ),
        methods,
        seed,
    ];
    root
}

/// What a command line asks for, once it parsed.
pub enum Run {
    /// `serve` (or no command): the flags, and whether `--host` (or `HUNTAWAY_HOST`) gave the address.
    Serve {
        flags: Box<ServeFlags>,
        host_given: bool,
    },
    Token {
        data_dir: Option<PathBuf>,
        hub: bool,
    },
    Rpc {
        method: Option<String>,
        json: Option<String>,
        env: Option<String>,
        list: bool,
    },
    ImportLegacy,
    SshHost {
        port: i64,
        data_dir: Option<String>,
    },
    InstallService {
        flags: Box<ServeFlags>,
        given: Vec<String>,
    },
    TelemetryInit(Option<String>),
    TelemetryTest(Option<String>),
    TelemetryBackfill {
        data_dir: Option<PathBuf>,
        url: Option<String>,
        dry_run: bool,
    },
    GoogleAuth {
        client_secret: Option<String>,
        credentials_dir: Option<String>,
        port: i64,
    },
    Methods,
    Seed {
        data_dir: PathBuf,
        repo: PathBuf,
        config_dir: String,
        model: String,
    },
    /// Done already (help, the version, a refusal): exit with this.
    Exit(i32),
}

/// The serve flags of `v`, read in their order.
fn serve_values(v: &Values) -> Result<(ServeFlags, bool), CliError> {
    let host = v.string("host")?;
    let host_given = host.is_some();
    let port = v.int("port")?.unwrap_or(7879);
    let path = |s: Option<String>| s.map(PathBuf::from);
    let flags = ServeFlags {
        host,
        port: u16::try_from(port).unwrap_or(0),
        data_dir: path(v.string("data-dir")?),
        ui_dir: path(v.string("ui-dir")?),
        name: v.string("name")?,
        token: v.string("token")?,
        demo: v.bool("demo")?,
        open_token: v.bool("open-token")?,
        profiles: v.many("profile"),
        skip_db_backup: v.bool("skip-db-backup")?,
        shim_bin: path(v.string("shim-bin")?),
        claude_bin: v.string("claude-bin")?,
        gh_bin: v.string("gh-bin")?,
        codex_bin: v.string("codex-bin")?,
        no_agents: v.bool("no-agents")?,
        hub: v.string("hub")?,
        hub_token: v.string("hub-token")?,
        no_discovery: v.bool("no-discovery")?,
        source_dir: path(v.string("source-dir")?),
        update_from: v.string("update-from")?,
        release_updates: v.string("release-updates")?,
        telemetry_url: v.string("telemetry-url")?,
    };
    if !(0..=65535).contains(&port) {
        // Where Node's listen refuses it.
        return Err(CliError::InvalidValue {
            option: "port".into(),
            value: port.to_string(),
            expected: "Expected a port, 0 to 65535".into(),
            argument: false,
        });
    }
    Ok((flags, host_given))
}

/// The command `parsed` chose, read from it (`commandImpl.parse`).
fn read(spec: &CommandSpec, parsed: &Parsed, argv: &[String]) -> Result<Run, CliError> {
    let env = |k: &str| std::env::var(k).ok();
    let leaf = parse::chosen(spec, &parsed.path);
    let v = Values {
        spec: leaf,
        parsed,
        env: &env,
    };
    let path: Vec<&str> = parsed.path.iter().map(String::as_str).collect();
    let run = match path.as_slice() {
        [] | ["serve"] => {
            let (flags, host_given) = serve_values(&v)?;
            v.arguments()?;
            Run::Serve {
                flags: Box::new(flags),
                host_given,
            }
        }
        ["token"] => {
            let data_dir = v.string("data-dir")?.map(PathBuf::from);
            let hub = v.bool("hub")?;
            v.arguments()?;
            Run::Token { data_dir, hub }
        }
        ["rpc"] => {
            let args = v.arguments()?;
            let env = v.string("env")?;
            let list = v.bool("list")?;
            Run::Rpc {
                method: args[0].clone(),
                json: args[1].clone(),
                env,
                list,
            }
        }
        ["import-legacy"] => {
            v.string("from")?;
            v.string("data-dir")?;
            v.bool("check")?;
            v.bool("force")?;
            v.bool("rehearsal")?;
            v.bool("replace")?;
            v.string("db")?;
            v.arguments()?;
            Run::ImportLegacy
        }
        ["ssh-host"] => {
            let port = v.int("port")?.unwrap_or(7879);
            let data_dir = v.string("data-dir")?;
            v.arguments()?;
            Run::SshHost { port, data_dir }
        }
        ["install-service"] => {
            let (flags, _) = serve_values(&v)?;
            v.arguments()?;
            // The flags as given, after the command's name.
            let at = argv
                .iter()
                .position(|a| a == "install-service")
                .map_or(0, |i| i + 1);
            Run::InstallService {
                flags: Box::new(flags),
                given: argv[at..].to_vec(),
            }
        }
        ["telemetry"] => {
            // No subcommand: its help, as effect/cli shows a command with nothing to run.
            v.arguments()?;
            return Ok(Run::Exit(-1));
        }
        ["telemetry", "init"] => {
            let url = v.string("url")?;
            v.arguments()?;
            Run::TelemetryInit(url)
        }
        ["telemetry", "test"] => {
            let url = v.string("url")?;
            v.arguments()?;
            Run::TelemetryTest(url)
        }
        ["telemetry", "backfill"] => {
            let data_dir = v.string("data-dir")?.map(PathBuf::from);
            let url = v.string("url")?;
            let dry_run = v.bool("dry-run")?;
            v.arguments()?;
            Run::TelemetryBackfill {
                data_dir,
                url,
                dry_run,
            }
        }
        ["google-auth"] => {
            let client_secret = v.string("client-secret")?;
            let credentials_dir = v.string("credentials-dir")?;
            let port = v
                .int("port")?
                .unwrap_or(i64::from(google_auth::CONSENT_PORT));
            v.arguments()?;
            Run::GoogleAuth {
                client_secret,
                credentials_dir,
                port,
            }
        }
        ["methods"] => {
            v.arguments()?;
            Run::Methods
        }
        ["seed"] => {
            let data_dir = PathBuf::from(v.string("data-dir")?.unwrap_or_default());
            let repo = PathBuf::from(v.string("repo")?.unwrap_or_default());
            let config_dir = v.string("config-dir")?.unwrap_or_default();
            let model = v.string("model")?.unwrap_or_else(|| "haiku".into());
            v.arguments()?;
            Run::Seed {
                data_dir,
                repo,
                config_dir,
                model,
            }
        }
        _ => return Ok(Run::Exit(1)),
    };
    Ok(run)
}

/// The log level `--log-level` asked for, if any.
pub fn log_level(parsed: &Parsed) -> Option<String> {
    parsed
        .globals
        .get("log-level")
        .and_then(|v| v.first().cloned())
}

/// Reads `argv` (without the program): what to run, or the exit of a command line that only asked for help or the
/// version, or was refused (its help on stdout, the refusal on stderr, as `Command.run` shows them).
pub fn interpret(argv: &[String]) -> (Run, Option<String>) {
    let spec = spec();
    let parsed = parse::parse(argv, &spec);
    let color = help::colors();
    let mut path = vec![spec.name.to_owned()];
    path.extend(parsed.path.iter().cloned());
    let leaf = parse::chosen(&spec, &parsed.path);
    let show = |errors: &[CliError]| {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", help::help(leaf, &path, color));
        let _ = out.flush();
        if !errors.is_empty() {
            eprintln!("{}", help::errors(errors, color));
        }
    };
    if !parsed.global_errors.is_empty() {
        let mut all = parsed.global_errors.clone();
        all.extend(parsed.errors.iter().cloned());
        show(&all);
        return (Run::Exit(1), None);
    }
    let given = |name: &str| parsed.globals.get(name).is_some_and(|v| !v.is_empty());
    if given("help") {
        show(&[]);
        return (Run::Exit(0), None);
    }
    if given("version") {
        println!("{}", help::version(spec.name, VERSION, color));
        return (Run::Exit(0), None);
    }
    if given("wizard") {
        eprintln!(
            "huntaway: --wizard isn't available on the Rust server (HE-141): give the command its flags"
        );
        return (Run::Exit(1), None);
    }
    if given("completions") {
        let shell = parsed.globals["completions"][0].clone();
        const SHELLS: &[&str] = &["bash", "zsh", "fish", "powershell", "sh", "pwsh"];
        if SHELLS.contains(&shell.as_str()) {
            eprintln!(
                "huntaway: --completions isn't available on the Rust server (HE-141); the TypeScript one prints them"
            );
        } else {
            show(&[CliError::InvalidValue {
                option: "completions".into(),
                value: shell,
                expected: SHELLS
                    .iter()
                    .map(|w| format!("\"{w}\""))
                    .collect::<Vec<_>>()
                    .join(" | "),
                argument: false,
            }]);
        }
        return (Run::Exit(1), None);
    }
    let level = log_level(&parsed);
    if let Some(l) = &level {
        const LEVELS: &[&str] = &[
            "all", "trace", "debug", "info", "warn", "warning", "error", "fatal", "none",
        ];
        if !LEVELS.contains(&l.as_str()) {
            show(&[CliError::InvalidValue {
                option: "log-level".into(),
                value: l.clone(),
                expected: LEVELS
                    .iter()
                    .map(|w| format!("\"{w}\""))
                    .collect::<Vec<_>>()
                    .join(" | "),
                argument: false,
            }]);
            return (Run::Exit(1), None);
        }
    }
    if !parsed.errors.is_empty() {
        show(&parsed.errors);
        return (Run::Exit(1), None);
    }
    match read(&spec, &parsed, argv) {
        Ok(Run::Exit(-1)) => {
            show(&[]);
            (Run::Exit(0), None)
        }
        Ok(run) => (run, level),
        Err(e) => {
            show(&[e]);
            (Run::Exit(1), None)
        }
    }
}

/// `import-legacy`: not ported (05-risks-and-open.md, Q9).
pub fn import_legacy() -> i32 {
    eprintln!(
        "huntaway: import-legacy isn't ported to the Rust server (docs/plan/rust/05-risks-and-open.md, Q9): run it with the TypeScript one (apps/server/bin/huntaway import-legacy)"
    );
    1
}

#[cfg(test)]
mod tests;
