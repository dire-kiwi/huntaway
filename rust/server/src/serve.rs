//! `huntaway serve`: starts the board and answers it, until it is told to stop.

use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

use crate::app::{App, Inner, spawn};
use crate::info;
use crate::platform::config::Config;

pub async fn run(config: Config) -> Result<(), String> {
    crate::update::restarts::adopt();
    crate::update::releases::start_installed(&config, &std::path::Path::new(&config.data_dir).join("app"));
    let progress = |step: serde_json::Value| println!("HUNTAWAY_PROGRESS {step}");
    let app = Inner::open(config, &progress).await?;
    crate::profiles::at_start(&app).map_err(|e| e.text())?;
    if app.config.demo {
        crate::demo::seed(&app).await.map_err(|e| e.text())?;
    }
    crate::projects::watch(&app);
    // The runs of the server before this one report to a board that reacts to it.
    crate::app::spawn("reactor", crate::reactor::reacting(app.clone()));

    let address = (app.config.host.trim_matches(['[', ']']).to_owned(), app.config.port);
    let listener = TcpListener::bind(&address).await.map_err(|e| format!("can't listen on {}:{}: {e}", address.0, address.1))?;
    let bound = listener.local_addr().map_err(|e| e.to_string())?;
    app.listening(bound.port());
    info!("serve", "listening on {bound} (host {}, data {})", app.identity.host_id, app.dir.text());
    let token = (!app.identity.token_given).then_some(&app.identity.token);
    println!("HUNTAWAY_READY {}", serde_json::json!({"port": bound.port(), "token": token}));
    begin(&app).await;

    let failed = |e: std::io::Error| e.to_string();
    let (mut stop, mut interrupt) = (signal(SignalKind::terminate()).map_err(failed)?, signal(SignalKind::interrupt()).map_err(failed)?);
    let router = crate::http::router(app.clone());
    let done = tokio::select! {
        done = async { axum::serve(listener, router).await } => done.map_err(failed),
        _ = stop.recv() => Ok(()),
        _ = interrupt.recv() => Ok(()),
    };
    crate::browser::end(&app).await;
    done
}

/// What goes on by itself while the server runs. The port is known by now, which agents are told.
async fn begin(app: &App) {
    use crate::{
        agents, assistant, automations, browser, desktop, docs, git, github, hosts, mcp, merge, permissions, plugins, profiles, push, review, runs, servers,
        tasks, telemetry, terminal, threads, update, workflows,
    };
    if let Err(e) = git::worktrees::recover(app).await {
        crate::error!("worktrees", "taking up the worktrees being set up failed: {e}");
    }
    if let Err(e) = permissions::expire_orphans(app) {
        crate::error!("permissions", "ending what ended runs asked failed: {e}");
    }
    if let Err(e) = runs::start::reattach(app).await {
        crate::error!("runs", "taking up the runs there were failed: {e}");
    }
    if let Err(e) = mcp::calls::resume(app) {
        crate::error!("mcp", "taking up the calls there were failed: {e}");
    }
    if let Err(e) = merge::resume(app).await {
        crate::error!("merge", "taking up the merge queues failed: {e}");
    }
    if let Err(e) = review::recover(app).await {
        crate::error!("review", "settling the reviews there were failed: {e}");
    }
    if let Err(e) = workflows::start::resume(app).await {
        crate::error!("workflows", "going on with the runs there were failed: {e}");
    }
    profiles::usage::start(app);
    let each = || app.clone();
    spawn("telemetry", telemetry::exporting(each()));
    spawn("lag", telemetry::lag::ticking(each()));
    plugins::start(app);
    spawn("threads", threads::pruning(each()));
    spawn("permissions", permissions::sweeping(each()));
    spawn("mcp", mcp::calls::pruning(each()));
    spawn("tasks", tasks::tmp::sweeping(each()));
    spawn("attachments", tasks::attachments::pruning(each()));
    spawn("push", push::watching(each()));
    spawn("servers", servers::scanning(each()));
    spawn("browser", browser::tending(each()));
    spawn("desktop", desktop::tending(each()));
    spawn("terminal", terminal::reaping(each()));
    spawn("agents", agents::tools::catching_up(each()));
    spawn("automations", automations::scheduler::running(each()));
    spawn("connections", assistant::connections::sweeping(each()));
    spawn("links", hosts::connections::dialling(each()));
    spawn("mesh", hosts::mesh::following(each()));
    spawn("uplink", hosts::uplink::taking(each()));
    spawn("discovery", hosts::discovery::responding(each()));
    spawn("settings sync", hosts::sync::observing(each()));
    spawn("settings sync", hosts::sync::exchange::exchanging(each()));
    hosts::hubs::start(app);
    spawn("documents", docs::task_documents::tidying(each()));
    spawn("titles", agents::stack_titles::resuming(each()));
    if let Err(e) = update::releases::settle(app) {
        crate::warn!("release", "settling the release this server runs: {e}");
    }
    spawn("release", update::releases::watching(each()));
    spawn("update", update::following(each()));
    if !app.config.no_agents {
        spawn("runs", runs::start::starting_unblocked(each()));
        spawn("merged", merge::landed::watching(each()));
        spawn("in review", review::watching::watching(each()));
        spawn("compaction", runs::compaction::compacting(each()));
        spawn("usage window", agents::usage_window::restarting(each()));
    }
    let stacks = git::restack::resume(app).and_then(|()| github::stacks::link_all(app));
    if let Err(e) = stacks {
        crate::error!("restack", "going on with what was due failed: {e}");
    }
    let own = each();
    spawn("tokens", async move { agents::tokens::count_pending(&own, None).await });
}
