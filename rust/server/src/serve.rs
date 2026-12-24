//! `huntaway serve`: starts the board and answers it, until it is told to stop.

use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

use crate::app::Inner;
use crate::info;
use crate::platform::config::Config;

pub async fn run(config: Config) -> Result<(), String> {
    let progress = |step: serde_json::Value| println!("HUNTAWAY_PROGRESS {step}");
    let app = Inner::open(config, &progress).await?;
    crate::profiles::at_start(&app).map_err(|e| e.text())?;
    crate::projects::watch(&app);
    crate::app::spawn("threads", crate::threads::pruning(app.clone()));

    let address = (app.config.host.trim_matches(['[', ']']).to_owned(), app.config.port);
    let listener = TcpListener::bind(&address).await.map_err(|e| format!("can't listen on {}:{}: {e}", address.0, address.1))?;
    let bound = listener.local_addr().map_err(|e| e.to_string())?;
    app.listening(bound.port());
    info!("serve", "listening on {bound} (host {}, data {})", app.identity.host_id, app.dir.text());
    let token = (!app.identity.token_given).then_some(&app.identity.token);
    println!("HUNTAWAY_READY {}", serde_json::json!({"port": bound.port(), "token": token}));

    let failed = |e: std::io::Error| e.to_string();
    let (mut stop, mut interrupt) = (signal(SignalKind::terminate()).map_err(failed)?, signal(SignalKind::interrupt()).map_err(failed)?);
    let router = crate::http::router(app.clone());
    tokio::select! {
        done = async { axum::serve(listener, router).await } => done.map_err(failed),
        _ = stop.recv() => Ok(()),
        _ = interrupt.recv() => Ok(()),
    }
}
