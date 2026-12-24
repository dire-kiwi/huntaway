//! The commands of `huntaway`.

mod adapters;
mod google_auth;
mod hooks;
mod mcp_stdio;
mod rpc;
mod service;
mod ssh_host;
mod telemetry;

use crate::platform::config::{Args, Config, Flag, SERVE, VERSION, process_env};
use crate::platform::data_dir::DataDir;
use crate::platform::identity::Identity;

struct Command {
    name: &'static str,
    about: &'static str,
    flags: &'static [Flag],
}

const TOKEN: &[Flag] = &[
    Flag { name: "data-dir", env: "HUNTAWAY_DATA_DIR", value: true, about: "The board's data folder (default ~/.local/share/huntaway-effect)" },
    Flag { name: "hub", env: "", value: false, about: "Print the hub token instead" },
];
const RPC: &[Flag] = &[
    Flag { name: "env", env: "", value: true, about: "scripts/test-server.sh's env file or data dir (default $HUNTAWAY_TEST_ENV, then .huntaway-test-env)" },
    Flag { name: "list", env: "", value: false, about: "Print the method names" },
];

const COMMANDS: &[Command] = &[
    Command { name: "serve", about: "Run the board's server (the default)", flags: SERVE },
    Command { name: "token", about: "Print the board token (or, with --hub, the hub token)", flags: TOKEN },
    Command {
        name: "rpc",
        about: "METHOD [JSON]: call a test server's RPC over HTTP and print the result as JSON (exit 1 with the tagged error on stderr; 2 for a bad method or payload)",
        flags: RPC,
    },
    Command {
        name: "google-auth",
        about: "Sign in to Google for the assistant's Gmail, Calendar and Drive, from a host that may have no browser",
        flags: google_auth::FLAGS,
    },
    Command { name: "install-service", about: "Install a systemd user service that runs this host at login, with serve's flags (needs --port)", flags: SERVE },
    Command { name: "ssh-host", about: "What a hub asks a machine it reached over SSH: its host, and its token", flags: ssh_host::FLAGS },
    Command {
        name: "telemetry",
        about: "init|test|backfill: make the ClickHouse tables, check they can be written to, or send what came before",
        flags: telemetry::FLAGS,
    },
];

fn help(command: Option<&Command>) -> String {
    let flags = |flags: &[Flag]| {
        let line = |f: &Flag| format!("  --{:<20} {}{}", f.name, f.about, if f.env.is_empty() { String::new() } else { format!(" [${}]", f.env) });
        flags.iter().map(line).collect::<Vec<_>>().join("\n")
    };
    match command {
        Some(c) => format!("huntaway {}\n{}\n\n{}", c.name, c.about, flags(c.flags)),
        None => {
            let commands = COMMANDS.iter().map(|c| format!("  {:<12} {}", c.name, c.about)).collect::<Vec<_>>().join("\n");
            format!(
                "huntaway [COMMAND] [FLAGS]\nA kanban board for orchestrating Claude Code and Codex agents\n\n{commands}\n\nThe server's flags:\n{}",
                flags(SERVE)
            )
        }
    }
}

fn no(why: &str) -> u8 {
    eprintln!("huntaway: {why}");
    1
}

fn told(done: Result<(), String>) -> u8 {
    done.map_or_else(|why| no(&why), |()| 0)
}

/// Runs what the arguments say, and answers the exit code.
pub async fn run(args: &[String]) -> u8 {
    // What the server has others run: none of them takes the flags below.
    match args.first().map(String::as_str) {
        Some("approval-hook") => return hooks::approval(args.get(1)),
        Some("gh-hook") => return hooks::gh(),
        Some("codex-run") => return adapters::codex(args.get(1)).await,
        Some("acp-run") => return adapters::acp(&args[1..]).await,
        Some("speech-worker") => return crate::speech::worker::run(args.get(1)),
        Some("mcp-stdio") => return mcp_stdio::run(args.get(1)).await,
        Some("gh-run") => return hooks::gh_run(&args[1..]),
        _ => {}
    }
    let word = args.first().map(String::as_str).filter(|a| !a.starts_with('-'));
    let command = match word {
        None => None,
        Some(word) => match COMMANDS.iter().find(|c| c.name == word) {
            Some(command) => Some(command),
            None => return no(&format!("no such command: {word}\n\n{}", help(None))),
        },
    };
    let own = if command.is_some() { &args[1..] } else { args };
    if own.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", help(command));
        return 0;
    }
    if own.first().is_some_and(|a| a == "--version") {
        println!("huntaway {}", Config::read(&Args::default(), &[], &process_env).map_or_else(|_| VERSION.into(), |c| c.version));
        return 0;
    }
    match command.map_or("serve", |c| c.name) {
        "token" => token(own),
        "rpc" => rpc::run(own).await,
        "install-service" => told(service::run(own).await),
        "ssh-host" => told(ssh_host::run(own).await),
        "telemetry" => told(telemetry::run(own).await),
        "google-auth" => google_auth::run(own).await,
        _ => match Args::read(SERVE, own).and_then(|given| Config::read(&given, own, &process_env)) {
            Ok(config) => match crate::serve::run(config).await {
                Ok(()) => 0,
                Err(why) => no(&why),
            },
            Err(why) => no(&why),
        },
    }
}

fn token(own: &[String]) -> u8 {
    let read = || -> Result<String, String> {
        let args = Args::read(TOKEN, own)?;
        let given = args.text("data-dir", &process_env, TOKEN).map(|d| vec!["--data-dir".to_owned(), d]).unwrap_or_default();
        let config = Config { token: None, ..Config::read(&Args::read(SERVE, &given)?, &given, &process_env)? };
        let identity = Identity::open(&config, &DataDir::open(&config.data_dir)?)?;
        Ok(if args.is_on("hub", &process_env, TOKEN) { identity.hub_token } else { identity.token })
    };
    match read() {
        Ok(token) => {
            println!("{token}");
            0
        }
        Err(why) => no(&why),
    }
}
