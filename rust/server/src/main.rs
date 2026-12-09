//! `huntaway-rs`: Huntaway's server in Rust (HE-141), for the same clients as the TS server (apps/server): the web
//! UI, `huntaway rpc`, the phone app and other hosts. `huntaway-rs [serve] [flags]` serves a data folder (a TS server's,
//! or a new one, made as the TS server makes it) with the same flags, environment, ready line, token rules and HTTP
//! edge (docs/plan/06-server.md, The CLI, Startup); its other commands are `huntaway`'s (`cli`, R9.3). Under
//! `bin/huntaway` (`HUNTAWAY_IMPL=rust`) it restarts, updates and starts releases as the TS server does (R9.1); on a
//! rehearsal folder it is the read-only server (R9.4).
//!
//! The composition root: what `serve` builds, in the order `Main.ts` builds its layers. The import guard and the data
//! folder; a release this host updated to, exec'd in its place; the identity; the database, migrated (with the backup
//! before); the boards `--demo` and `--profile` ask for; then the RPC server over the board's reads, and the HTTP edge.

use std::path::PathBuf;
use std::sync::Arc;

use huntaway_platform::config::{ServeFlags, ServerConfig, VERSION, release_build};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_platform::{DataDir, StartupError, import_guard, logging, open_files, progress};
use huntaway_server::board::Board;
use huntaway_server::cli::{self, Run};
use huntaway_server::seed::Seeder;
use huntaway_server::{http, lifecycle, rpc, serving, telemetry_cli, ui};
use huntaway_store::datadir::files::ImportRecord;
use huntaway_update::supervisor::Supervisor;

fn main() {
    // The hook commands an agent CLI runs for a tool call (`huntaway-rs approval-hook '<rules>'`, `gh-hook`, `gh-run`):
    // before anything of the server, so they start in milliseconds, with the TypeScript launcher's protocol.
    let args: Vec<String> = std::env::args_os()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if let Some(name) = args.get(1)
        && let Some(code) = huntaway_hooks::run(name, &args[2..])
    {
        std::process::exit(code);
    }
    // The Codex and ACP adapters, a run's own process under ia-shim (`huntaway-rs codex-run <dir>/codex.json`,
    // `huntaway-rs acp-run [--list-models] <spec.json>`): the TypeScript launcher's entry files, as the hooks are.
    if let Some(name) = args.get(1)
        && let Some(code) = huntaway_agents::run_adapter(name, &args[2..])
    {
        std::process::exit(code);
    }
    match args.get(1).map(String::as_str) {
        // The release smoke test depends on this exact form. A release's version is its build.json's.
        Some("--version") => {
            let exe = std::env::var_os("HUNTAWAY_EXE").map(PathBuf::from);
            let version = release_build(exe.as_deref())
                .ok()
                .flatten()
                .map_or_else(|| VERSION.to_owned(), |b| b.version);
            println!("huntaway {version}");
            return;
        }
        // The stdio-to-HTTP MCP bridge (an entry file of its own in the launcher, so not through the command line).
        Some("mcp-stdio") => std::process::exit(mcp_stdio(args.get(2).cloned())),
        _ => {}
    }
    let (run, level) = cli::interpret(&args[1..]);
    let code = match run {
        Run::Exit(code) => code,
        Run::Serve { flags, host_given } => report(serve(*flags, host_given, level.as_deref())),
        Run::Token { data_dir, hub } => report(token(data_dir, hub)),
        Run::Rpc {
            method,
            json,
            env,
            list,
        } => cli::rpc::run(method, json, env, list),
        Run::ImportLegacy => cli::import_legacy(),
        Run::SshHost { port, data_dir } => cli::ssh_host::run(port, data_dir),
        Run::InstallService { flags, given } => cli::install_service::run(*flags, given),
        Run::TelemetryInit(url) => {
            on_runtime(async move { telemetry_cli::init(url.as_deref()).await })
        }
        Run::TelemetryTest(url) => {
            on_runtime(async move { telemetry_cli::test(url.as_deref()).await })
        }
        Run::TelemetryBackfill {
            data_dir,
            url,
            dry_run,
        } => on_runtime(
            async move { telemetry_cli::backfill(data_dir, url.as_deref(), dry_run).await },
        ),
        Run::GoogleAuth {
            client_secret,
            credentials_dir,
            port,
        } => cli::google_auth::run(client_secret, credentials_dir, port),
        Run::Methods => {
            // The contract's methods in its order: the tag, the scope it needs (`public` for none), and whether this
            // server serves it or answers `Unavailable`.
            let registry = rpc::registry();
            for (m, served) in rpc::catalog::listing(&registry) {
                let scope = m.scope.map(|s| s.as_str()).unwrap_or("public");
                let how = if served { "served" } else { "unavailable" };
                println!("{}\t{scope}\t{how}", m.tag);
            }
            0
        }
        Run::Seed {
            data_dir,
            repo,
            config_dir,
            model,
        } => report(seed(data_dir, repo, config_dir, model)),
    };
    std::process::exit(code)
}

/// A command's end as `bin.ts` reports a `StartupError`: `huntaway: <reason>` on stderr and exit 1.
fn report(result: Result<(), String>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(reason) => {
            eprintln!("huntaway: {reason}");
            1
        }
    }
}

/// A command's future (`telemetry`'s), on a runtime of its own.
fn on_runtime(f: impl std::future::Future<Output = i32>) -> i32 {
    match runtime() {
        Ok(rt) => rt.block_on(f),
        Err(reason) => report(Err(reason)),
    }
}

fn mcp_stdio(url: Option<String>) -> i32 {
    match runtime() {
        Ok(rt) => {
            let headers = huntaway_mcp::stdio::headers_from(
                std::env::var("HUNTAWAY_MCP_HEADERS").ok().as_deref(),
            );
            // Its stdin ended: what's still going stops with it.
            rt.block_on(huntaway_mcp::stdio::run(&url.unwrap_or_default(), headers))
        }
        Err(reason) => report(Err(reason)),
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        // 8 MiB for the workers and the blocking pool (it takes the same size), not tokio's 2 MiB: defence in depth
        // for recursive code over deep JSON. What reads deep JSON (huntaway_protocol::json_text, up to 1024 levels)
        // converts and drops it on a grown stack, and the RPC parser refuses requests past 128 levels; but a debug
        // build's (Cranelift's) frames are large, and a value 1024 levels deep that some other path clones, writes
        // or drops on a 2 MiB worker would abort the whole host.
        .thread_stack_size(8 * 1024 * 1024)
        .build()
        .map_err(|e| format!("can't start the runtime: {e}"))
}

fn token(data_dir: Option<PathBuf>, hub: bool) -> Result<(), String> {
    let mut flags = ServeFlags::defaults();
    flags.data_dir = data_dir.or(flags.data_dir);
    let config = ServerConfig::from_flags(flags).map_err(|e| e.0)?;
    let data = DataDir::open(&config.data_dir).map_err(|e| StartupError::from(e).0)?;
    let identity = Identity::load(&data, &config).map_err(|e| e.0)?;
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

fn seed(data_dir: PathBuf, repo: PathBuf, config_dir: String, model: String) -> Result<(), String> {
    // Quiet: what it did is its output; the server it seeds for logs its own start.
    runtime()?.block_on(async move {
        let data = DataDir::open(&data_dir).map_err(|e| StartupError::from(e).0)?;
        let events = Arc::new(Events::new());
        let (db, _) = Db::open(&data, events, false, &mut |_| {}).map_err(|e| e.0)?;
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| "/".into());
        let seeder = Seeder::new(Arc::new(db), data, home);
        let (profile, project) = seeder.test_board(&config_dir, &model, &repo).await?;
        println!("export HUNTAWAY_TEST_PROFILE={profile}");
        println!("export HUNTAWAY_TEST_PROJECT={project}");
        println!("export HUNTAWAY_TEST_REPO={}", repo.display());
        Ok(())
    })
}

/// Resolves once the process that started this server as its supervisor has gone (apps/server/src/update/
/// Supervisor.ts): with `HUNTAWAY_SUPERVISOR_PID` naming this process's parent, the server doesn't outlive it (bin/
/// huntaway killed with SIGKILL, a test that panicked). Without it, never.
async fn supervisor_gone(pid: Option<u32>) {
    match pid {
        Some(pid) => {
            let mut every = tokio::time::interval(std::time::Duration::from_secs(1));
            while std::os::unix::process::parent_id() == pid {
                every.tick().await;
            }
            tracing::warn!(
                module = "supervisor",
                "bin/huntaway ({pid}) has gone; shutting down"
            );
        }
        None => std::future::pending().await,
    }
}

/// What TERM, INT, or the supervisor's going ends.
async fn shutdown(supervisor: Option<u32>) {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("a TERM handler");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
        _ = supervisor_gone(supervisor) => {}
    }
}

fn serve(flags: ServeFlags, host_given: bool, level: Option<&str>) -> Result<(), String> {
    logging::init_at(level);
    // Before it, and a release exec'd in its place, opens anything.
    open_files::raise();
    let config = ServerConfig::from_flags(flags).map_err(|e| e.0)?;
    runtime()?.block_on(async move {
        // Startup step 1: the guard, before the identity and the database are built. A rehearsal folder is served
        // read-only, and listens on this machine only unless `--host` (or HUNTAWAY_HOST) says otherwise.
        let data = DataDir::open(&config.data_dir).map_err(|e| StartupError::from(e).0)?;
        match import_guard::check(&data).map_err(|e| e.0)? {
            Some(record) if record.rehearsal => {
                let mut config = config;
                if !host_given {
                    config.host = "127.0.0.1".into();
                }
                serve_read_only(config, record).await.map_err(|e| e.0)
            }
            _ => {
                // A release this host updated to is exec'd in this one's place (`Releases.execInstalled`).
                huntaway_update::releases::exec_installed(&config, &Supervisor::of(&config));
                run(config).await.map_err(|e| e.0)
            }
        }
    })
}

/// A rehearsal (`ReadOnlyMain`, R9.4): the board's reads over the folder's own database and identity, with
/// `AuthReadOnly` and the read-only routes (`rpc::readonly`), on the RPC, health and UI routes only. It starts no loop,
/// reactor, recovery, MCP, demo, links, updates or telemetry export.
async fn serve_read_only(
    mut config: ServerConfig,
    record: ImportRecord,
) -> Result<(), StartupError> {
    let data = DataDir::open(&config.data_dir)?;
    config.data_dir = data.root.clone();
    // No token-less way in: the open token is never given on a rehearsal.
    config.open_token = false;
    let identity = Identity::load(&data, &config)?;
    let events = Arc::new(Events::new());
    let (db, _) = Db::open(&data, events.clone(), config.skip_db_backup, &mut |step| {
        progress::print(&step)
    })?;
    let db = Arc::new(db);
    let address = format!("{}:{}", config.host, config.port);
    let supervisor = config.supervisor.as_ref().map(|s| s.pid);
    let board = Board::new(db.clone(), Some(config.home.clone()));
    let server = Arc::new(rpc::Server::new_with(
        config,
        identity,
        db,
        board,
        events,
        Some(record.clone()),
    ));
    let listener = tokio::net::TcpListener::bind(&address)
        .await
        .map_err(|e| StartupError(format!("can't listen on {address}: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| StartupError(e.to_string()))?
        .port();
    tracing::info!(
        "read-only rehearsal of {}: listening on http://{}:{port} (host {}, data {})",
        record.from,
        server.config.host,
        server.identity.host_id,
        server.config.data_dir.display()
    );
    let ready = serde_json::json!({
        "port": port,
        "token": if server.identity.token_given { None } else { Some(server.identity.token.clone()) },
    });
    println!("HUNTAWAY_READY {ready}");
    let app = http::read_only_router(server);
    tokio::select! {
        () = serving::serve(listener, app, Default::default()) => Ok(()),
        _ = shutdown(supervisor) => Ok(()),
    }
}

async fn run(mut config: ServerConfig) -> Result<(), StartupError> {
    // 1. Two servers never act as one host; the folder, made and resolved.
    let data = DataDir::open(&config.data_dir)?;
    config.data_dir = data.root.clone();
    let identity = Identity::load(&data, &config)?;
    // 2. The database, brought up to this build's schema.
    let events = Arc::new(Events::new());
    let (db, _) = Db::open(&data, events.clone(), config.skip_db_backup, &mut |step| {
        progress::print(&step)
    })?;
    progress::print(&progress::start_step());
    let db = Arc::new(db);
    // 3. The boards asked for: the demo, then `--profile`'s; every profile's scratch folder.
    let seeder = Seeder::new(db.clone(), data.clone(), config.home.clone());
    if config.demo {
        seeder.demo().await.map_err(StartupError)?;
    }
    seeder
        .ensure_profiles(&config.profiles)
        .map_err(StartupError)?;
    seeder.profile_folders().map_err(StartupError)?;
    let (ui, web, _) = ui::builds_of(&config);
    if !ui.join("index.html").is_file() && !web.join("index.html").is_file() {
        tracing::warn!(
            "no built UI in {}/: run pnpm build, or give --ui-dir",
            ui.display()
        );
    }
    // 4. The areas, and the reactor over their changes. 5. Recovery.
    let address = format!("{}:{}", config.host, config.port);
    let supervisor = config.supervisor.as_ref().map(|s| s.pid);
    let board = Board::new(db.clone(), Some(config.home.clone()));
    let agent_env = config.agent_env();
    let server = Arc::new(rpc::Server::new(
        config,
        identity,
        db.clone(),
        board,
        events,
    ));
    // `TaskDeletion`: what the board's `Areas::delete_task` goes through (runs stopped, worktree removed).
    huntaway_server::task_deletion::register(&server);
    let _ticker = server.lag.spawn_ticker();
    // R7.11: the logs tee, beside server.log's lines.
    server.telemetry.install_tee();
    // The MCP area (R4.1): the board's MCP servers with the built-in tools, and the dispatcher over `mcp_calls`; an
    // approval rule's ask goes to the user through the permission prompts (R4.2), and the assistant's board calls are
    // held to its profile's rules (R4.5). The board's tools (R4.3, R4.4) are over the areas, and their links to the
    // runs, prompts and pull requests over the server's (`board_links`); the wait's hooks wrap the permissions'.
    let dirs = Arc::new(huntaway_runs::dir::RunDir::new(&data, VERSION));
    let tools = huntaway_mcp::board::Board::new(huntaway_mcp::board::BoardParts {
        areas: server.areas.clone(),
        threads: server.threads.clone(),
        dirs: dirs.clone(),
        host_name: server.identity.host_name.clone(),
        links: Arc::new(huntaway_server::board_links::ServerLinks::new(
            server.clone(),
        )),
        agent_env,
    });
    let mcp = huntaway_mcp::Mcp::new(huntaway_mcp::calls::Parts {
        db: db.clone(),
        dirs,
        servers: Arc::new(huntaway_mcp::servers::McpServers::new(VERSION)),
        hooks: tools.hooks(Arc::new(huntaway_mcp::hooks::PermissionHooks {
            permissions: server.permissions.clone(),
        })),
        rules: Arc::new(huntaway_mcp::hooks::ApprovalRulesOf {
            rules: server.approval_rules.clone(),
        }),
        host_id: server.identity.host_id.clone(),
        host_name: server.identity.host_name.clone(),
    });
    // R4.3: the board's tools first; R7.7's browser and html tools then replace their stubs.
    huntaway_mcp::board::register(&mcp.servers, &tools);
    // R7.7: each task's browser, and the `browser` server's tools, over the MCP area; and the board's `html_render`
    // and `html_preview`, whose previews use its Chrome. Idle pages close every minute; a new SOCKS proxy closes Chrome.
    huntaway_machine::browser::tools::register(&mcp.servers, server.browsers.clone());
    huntaway_machine::browser::html::register(
        &mcp.servers,
        server.browsers.clone(),
        server.config.data_dir.clone(),
    );
    // R7.8: the `desktop` server's tools, served while computer use is on and there's a driver.
    huntaway_machine::desktop::tools::register(
        &mcp.servers,
        server.desktop.clone(),
        &server.identity.host_name,
    );
    let _browser_reaper = server.browsers.spawn_reaper();
    let _proxy_follower = server.browsers.spawn_proxy_follower(server.events.clone());
    // R7.3: the automation tools in their stubs' places.
    huntaway_mcp::automations::register(
        &mcp.servers,
        server.automations().clone(),
        server.permissions.clone(),
        &server.identity.host_name,
    );
    // R7.6: the learning tools, in their stubs' places.
    mcp.servers.add(
        huntaway_mcp::tool::BOARD_SERVER,
        huntaway_mcp::tools::learning::tools(server.learning.clone(), db.clone()),
    );
    let mcp_routes = mcp.router(&server.identity.token);
    // The runs area (R3.4, R3.5): agents' runs, their input and their ends, over the git and MCP areas; it registers
    // its `RunLink` with the permission prompts and the questions.
    let runs = Arc::new(huntaway_server::runs_area::RunsArea::new(&server, &mcp));
    server.set_runs(runs.clone());
    // R7.9: the `spaces` server's tools, served while the host's page has them on and Docker answers. Its links name
    // the board by `public_url`, else this server on 127.0.0.1.
    let board_url: Arc<dyn Fn() -> String + Send + Sync> = Arc::new({
        let (db, runs) = (db.clone(), runs.clone());
        move || {
            let set = db
                .read(huntaway_store::rows::settings::host_settings)
                .ok()
                .and_then(|s| s.public_url)
                .unwrap_or_default();
            match set.trim() {
                "" => format!(
                    "http://127.0.0.1:{}",
                    runs.port.load(std::sync::atomic::Ordering::Relaxed)
                ),
                url => url.to_owned(),
            }
        }
    });
    huntaway_machine::spaces::tools::register(
        &mcp.servers,
        Arc::new(huntaway_machine::spaces::tools::SpacesTools {
            spaces: server.spaces.clone(),
            sign_ins: server.sign_ins.clone(),
            hooks: Arc::new(huntaway_mcp::hooks::PermissionHooks {
                permissions: server.permissions.clone(),
            }),
            host_name: server.identity.host_name.clone(),
            board_url,
            teleport: server.teleport.clone(),
        }),
    );
    // R5.3: the gh server's tools, in their stubs' places, and the watcher of pull requests merged on GitHub.
    let github = &server.git().github;
    huntaway_mcp::gh::register(
        &mcp.servers,
        huntaway_mcp::gh::GhTools {
            gh: github.gh.clone(),
            dirs: mcp.calls.dirs().clone(),
            reads: server.git().base.reads.clone(),
        },
    );
    github.merged.set_is_running(Arc::new({
        let runs = runs.runs.clone();
        move |id: &str| runs.is_running(id)
    }));
    let _merged_watcher = github.merged.spawn();
    // R7.14: an agent's approved `update_project` with a new folder relocates it; projects' fingerprints are
    // recorded at start and hourly (`Projects.recorder`).
    let _ = tools.relocation.set(server.git().relocation.clone());
    let _recorder = tokio::spawn({
        let areas = server.areas.clone();
        async move {
            let mut every = tokio::time::interval(std::time::Duration::from_secs(60 * 60));
            loop {
                every.tick().await;
                areas.projects_record_fingerprints().await;
            }
        }
    });
    // 9.2: whether projects' folders are repositories with commits, read again as they change outside the board
    // (`Projects.gitSweeper`).
    let _git_sweeper = server.areas.spawn_projects_git_sweeper();
    // 4.8: a restack waits for the agents (and reviewers) in a level's worktree, as the runs area knows them.
    server.git().restack.set_is_running(Arc::new({
        let runs = runs.runs.clone();
        move |id: &str| runs.is_running(id)
    }));
    // R5.4, R5.5: reviews, summaries, merges and stacks, over the runs and git areas.
    let flow = huntaway_server::flow_area::build(&server, &runs);
    server.set_flow(flow.clone());
    // R5.4: the reviewers' `submit_review`, in its stub's place.
    huntaway_server::flow_area::register_tools(&mcp.servers, flow.clone());
    // R7.4: the workflow tools, in their stubs' places.
    huntaway_mcp::workflows::register(
        &mcp.servers,
        flow.workflows.clone(),
        server.permissions.clone(),
        &server.identity.host_name,
    );
    // R5.4: the pull requests of tasks in In review, read every 2 minutes (a sweep every 15 s).
    let _in_review = flow.in_review.spawn();
    // R7.3: the automations send their messages through the runs area.
    server.automations().set_messenger(Arc::new(
        huntaway_flow::automations::service::RunsMessenger(runs.runs.clone()),
    ));
    // R7.5: the assistant area registers with the routines, the launch and the turns (`AssistantHooks`), sends its
    // messages through the runs area, puts `request_connection` in its stub's place, and looks at its open connection
    // cards now and every 30 s (`Connections.watcher`).
    let assistant = server.assistant().clone();
    assistant.register(&server, &runs);
    huntaway_mcp::board::connections::register(&mcp.servers, &tools, assistant.connections.clone());
    let _connections = assistant.connections.spawn_watcher();
    // Startup step 4: attachments nothing refers to, now and every 6 hours.
    let _pruner = server.areas.spawn_attachments_pruner();
    // Every thread's log pruned to its last day: now, then every hour.
    let _thread_pruner = server.threads.spawn_pruner();
    // The port is taken before recovery, so the runs it starts again (a queued message sent) know their MCP URL;
    // connections wait in the backlog until the server serves.
    let listener = tokio::net::TcpListener::bind(&address)
        .await
        .map_err(|e| StartupError(format!("can't listen on {address}: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| StartupError(e.to_string()))?
        .port();
    runs.port.store(port, std::sync::atomic::Ordering::Relaxed);
    // R8.1: the links this host dials, the hubs it dials in to (`--hub`) and the mDNS responder, once it listens.
    let _hosts = server.hosts.start(&server.config, &server.identity, port);
    // R8.2: board tool calls across hosts: the other hosts this host's agents' calls go to, the calls other hosts'
    // agents make here (`tools.call`, and `link.upcalls` held open on each host this one dials).
    server.set_tool_calls(mcp.calls.clone());
    mcp.calls
        .set_other_hosts(Arc::new(huntaway_server::host_tools::LinkedHosts {
            conns: server.hosts.conns.clone(),
            hubs: server.hosts.hubs.clone(),
            uplink: server.hosts.uplink.clone(),
        }));
    tools.set_across(mcp.calls.across());
    let _served = huntaway_server::host_tools::spawn_served(&server);
    server.telemetry.set_port(port);
    // R7.13: the plugins, in the Node plugin host, once the port their links name is known; before recovery, so the
    // runs it starts again are served their servers.
    huntaway_server::plugins_area::start(&server, &mcp.servers, runs.port.clone()).await;
    // HE-148: the images server, defined after the plugins' as the TypeScript's is: launches list them in that order.
    huntaway_mcp::images::tools::register(&mcp.servers, &server.images);
    // Startup step 5, then the reactor (lifecycle). Recovery's `permissions.expireOrphans` first, as Recovery.ts has
    // it: prompts whose run had ended expire, before runs are re-attached.
    if let Err(e) = server.permissions.expire_orphans() {
        tracing::error!(
            module = "recovery",
            "expiring orphaned prompts failed: {e:?}"
        );
    }
    lifecycle::recovery::run(&server.areas, Some(&runs), Some(server.git()), Some(&flow)).await;
    let _reactor = lifecycle::reactor::spawn(lifecycle::reactor::Reactor {
        areas: server.areas.clone(),
        threads: Some(server.threads.clone()),
        runs: Some(runs.clone()),
        git: Some(server.git().clone()),
        terminals: Some(server.terminals.clone()),
        permissions: Some(server.permissions.clone()),
        flow: Some(flow.clone()),
        automations: Some(server.automations().clone()),
    });
    // R7.11: the push watcher, over the board's events from here on; telemetry's exporter, its minute's metrics and
    // `server_start`.
    let _push = server.push.spawn();
    let _exporter = server.telemetry.spawn_exporter(&server.events.boot);
    // R7.3: the automations' scheduler (`Scheduler.loop`): runs a stop interrupted marked so, then a pass every 5 s,
    // and old runs and routine threads pruned now and hourly.
    let _automations = server.automations().spawn_loops();
    // The sweeper: routine runs' prompts denied once they expire, now and every 15 s.
    let _sweeper = server.permissions.spawn_sweeper();
    // A deleted project's approvals expire (`Approvals.projectsDeleted`).
    let _projects_deleted = server.permissions.spawn_projects_deleted(&server.events);
    // R7.1: tool terminals no board keeps open, and the sessions of tasks that are gone, ended every 30 s.
    let _reaper = server.terminals.spawn_reaper();
    // Tasks waiting for a usage limit carry on once it resets; idle sessions are compacted; the tasks' servers are
    // looked for; the shares a stopped board left are cleared (`RunLoops`); the 5-hour windows restarted (R3.6, R3.7).
    let _limit_resets = runs.runs.spawn_limit_resets();
    // R7.2: settings sync's skill sources cloned (and removed ones' clones deleted), now and on each change; a deleted
    // task's documents and skills folders, and a deleted project's tasks' documents, removed.
    let _sources = server.agent_tools.spawn_catching_up();
    let _settings_sync = huntaway_server::settings_sync::spawn_observer(
        server.settings_sync().clone(),
        &server.events,
    );
    // R8.3: settings sync's exchange over the live links (and on this host's own synced changes).
    let _sync_exchange = huntaway_hosts::sync_links::spawn(
        server.hosts.conns.clone(),
        server.settings_sync().clone(),
        &server.events,
    );
    let _folders = huntaway_server::runs_area::spawn_folder_cleanup(&server);
    // Startup step 4: the temp folders of done and deleted tasks, now and every 10 minutes (`TaskTmp.sweeper`).
    let _task_tmp = server.git().task_tmp.spawn_sweeper();
    let _compaction = runs.runs.spawn_compaction();
    let _scanner = runs.dev_servers.spawn_scanner();
    if let Err(e) = runs.port_forwards.reset() {
        tracing::warn!(
            module = "runs",
            "clearing the shares a stopped board left: {e:?}"
        );
    }
    let _window = runs.usage_window.spawn_loop();
    // Recovery's `toolCalls.resume` (the MCP area isn't on `Server`): board calls cut short are taken up again.
    mcp.start();
    // R9.1: restarts, updates, release updates and the user service (`admin.*`); release checks and
    // `--update-from`'s deployment followed in the background.
    let updater = updater(&server);
    server.set_updater(updater.clone());
    let _releases = updater.releases().spawn();
    let _deployed = updater.spawn();
    // Only now, listening, has a release come up: it becomes current. One that fails before this stays `trying`, and
    // the next start marks it bad and goes back (`exec_installed`).
    updater.releases().settle();
    // 6. Listening.
    tracing::info!(
        "listening on http://{}:{port} (host {}, data {})",
        server.config.host,
        server.identity.host_id,
        server.config.data_dir.display()
    );
    // What the desktop shell and the test scripts read: `HUNTAWAY_READY {"port":…,"token":…}`, the token null when
    // it was given.
    let ready = serde_json::json!({
        "port": port,
        "token": if server.identity.token_given { None } else { Some(server.identity.token.clone()) },
    });
    println!("HUNTAWAY_READY {ready}");
    // From now on the launcher starts the server again if it crashes (step 6).
    updater.restarts().supervisor.started();
    let browsers = server.browsers.clone();
    let desktop = server.desktop.clone();
    let app = http::router_with(server, mcp_routes);
    let ended = tokio::select! {
        () = serving::serve(listener, app, Default::default()) => Ok(()),
        // Open websockets would hold a graceful shutdown; the TS server exits within 2 s regardless.
        _ = shutdown(supervisor) => Ok(()),
    };
    // The headless Chrome is asked to close, so its profile (cookies, storage) is written out, as the TS server's
    // scope does; killed after 5 s at most.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), browsers.shutdown()).await;
    // The Cua Driver too: its stdin closed, killed after 5 s.
    desktop.shutdown().await;
    ended
}

/// The update area over `server` (R9.1): its restart job, releases, user service and updater.
fn updater(server: &Arc<rpc::Server>) -> Arc<huntaway_update::updater::Updater> {
    use huntaway_update::{releases, restarts, service, updater};
    let config = &server.config;
    let restarts = restarts::Restarts::new(
        server.events.clone(),
        Supervisor::of(config),
        config.args.clone(),
    );
    let db = server.db.clone();
    let releases = releases::Releases::new(
        releases::ReleaseConfig::of(config),
        server.events.clone(),
        restarts.clone(),
        Arc::new(move || {
            db.read(huntaway_store::rows::settings::host_settings)
                .map(|s| s.release_prereleases)
                .unwrap_or(false)
        }),
    );
    let service = Arc::new(service::Service {
        config: service::ServiceConfig::of(config),
        systemd: Arc::new(service::RealSystemd {
            runtime_dir: config.runtime_dir.clone(),
        }),
        port: config.port,
        server: config.clone(),
        restarts: restarts.clone(),
    });
    let db = server.db.clone();
    updater::Updater::new(updater::UpdaterParts {
        config: updater::UpdaterConfig::of(config),
        boot_id: server.about.boot_id.clone(),
        started_at: server.about.started_at.clone(),
        running: server.about.commit(),
        restarts,
        releases,
        service,
        running_agents: Arc::new(move || {
            db.read(huntaway_store::rows::run::active)
                .map(|runs| runs.len())
                .unwrap_or(0)
        }),
    })
}
