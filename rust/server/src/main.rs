//! `huntaway-rs`: Huntaway's server in Rust (HE-141), for the same clients as the TS server (apps/server): the web
//! UI, `huntaway rpc`, the phone app and other hosts. `huntaway-rs [serve] [flags]` serves a data folder the TS server
//! made, with the same flags, environment, ready line, token rules and HTTP edge (docs/plan/06-server.md, The CLI,
//! Startup). It reads the board and changes nothing yet.

use std::sync::Arc;

use clap::{Parser, Subcommand};

use huntaway_server::config::{Config, ServeFlags, VERSION};
use huntaway_server::identity::Identity;
use huntaway_server::{about, db, http, rpc};

#[derive(Parser)]
#[command(
    name = "huntaway-rs",
    about = "Huntaway: a kanban board for orchestrating Claude Code and Codex agents (the Rust server)",
    args_conflicts_with_subcommands = true,
    disable_version_flag = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    serve: ServeFlags,
}

#[derive(Subcommand)]
enum Command {
    /// Run the board's server (the default)
    Serve(Box<ServeFlags>),
    /// Print the board token (or, with --hub, the hub token)
    Token {
        /// The board's data folder (default ~/.local/share/huntaway-effect)
        #[arg(long, env = "HUNTAWAY_DATA_DIR")]
        data_dir: Option<std::path::PathBuf>,
        /// Print the hub token instead
        #[arg(long)]
        hub: bool,
    },
    /// Print the RPC methods this server answers
    Methods,
}

/// A log line as the TS server writes one: `2026-11-29T09:29:04.022Z  INFO server: …`.
fn log(level: &str, message: &str) {
    println!("{}  {level} server: {message}", about::now_iso());
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("huntaway {VERSION}");
        return;
    }
    let cli = Cli::parse();
    let result = match cli.command {
        None => serve(cli.serve),
        Some(Command::Serve(flags)) => serve(*flags),
        Some(Command::Token { data_dir, hub }) => token(data_dir, hub),
        Some(Command::Methods) => {
            rpc::method_names().for_each(|m| println!("{m}"));
            Ok(())
        }
    };
    if let Err(reason) = result {
        eprintln!("huntaway: {reason}");
        std::process::exit(1);
    }
}

fn token(data_dir: Option<std::path::PathBuf>, hub: bool) -> Result<(), String> {
    #[derive(Parser)]
    struct Defaults {
        #[command(flatten)]
        flags: ServeFlags,
    }
    let mut flags = Defaults::parse_from(["huntaway-rs"]).flags;
    flags.data_dir = data_dir.or(flags.data_dir);
    let config = Config::from_flags(flags)?;
    let identity = Identity::load(&config)?;
    println!(
        "{}",
        if hub {
            identity.hub_token
        } else {
            identity.token
        }
    );
    Ok(())
}

/// Resolves once the process that started this server as its supervisor has gone (apps/server/src/update/
/// Supervisor.ts): with `HUNTAWAY_SUPERVISOR_PID` naming this process's parent, the server doesn't outlive it (bin/
/// huntaway killed with SIGKILL, a test that panicked). Without it, never.
async fn supervisor_gone() {
    let supervisor = std::env::var("HUNTAWAY_SUPERVISOR_PID")
        .ok()
        .and_then(|p| p.parse::<u32>().ok());
    match supervisor {
        Some(pid) if pid > 1 && std::os::unix::process::parent_id() == pid => {
            let mut every = tokio::time::interval(std::time::Duration::from_secs(1));
            while std::os::unix::process::parent_id() == pid {
                every.tick().await;
            }
        }
        _ => std::future::pending().await,
    }
}

fn serve(flags: ServeFlags) -> Result<(), String> {
    let config = Config::from_flags(flags)?;
    let identity = Identity::load(&config)?;
    let db = db::Db::open(&config.data_dir.join("board.db")).map_err(|e| match e {
        db::Fail::Defect(d) => d,
        db::Fail::Error(e) => format!("{e:?}"),
    })?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("can't start the runtime: {e}"))?;
    runtime.block_on(async move {
        let address = format!("{}:{}", config.host, config.port);
        let listener = tokio::net::TcpListener::bind(&address)
            .await
            .map_err(|e| format!("can't listen on {address}: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let server = Arc::new(rpc::Server::new(config, identity, db));
        log(
            "INFO",
            &format!(
                "listening on http://{}:{port} (host {}, data {})",
                server.config.host,
                server.identity.host_id,
                server.config.data_dir.display()
            ),
        );
        // What the desktop shell and the test scripts read: `HUNTAWAY_READY {"port":…,"token":…}`, the token null when
        // it was given.
        let ready = serde_json::json!({
            "port": port,
            "token": if server.identity.token_given { None } else { Some(server.identity.token.clone()) },
        });
        println!("HUNTAWAY_READY {ready}");
        let app = http::router(server);
        let shutdown = async {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("a TERM handler");
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
                _ = supervisor_gone() => log("WARN", "the supervisor has gone; shutting down"),
            }
        };
        tokio::select! {
            served = axum::serve(listener, app) => served.map_err(|e| e.to_string()),
            // Open websockets would hold a graceful shutdown; the TS server exits within 2 s regardless.
            _ = shutdown => Ok(()),
        }
    })
}
