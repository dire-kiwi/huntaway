//! Dialling in to the hubs of `--hub`, for them to reach this host without its being reachable.

use std::time::Duration;

use tokio::time::Instant;

use super::Backoff;
use super::connections::{let_back, via_hub, ws_url};
use super::peer::{self, Peer};
use crate::app::App;
use crate::contract::types::LinkHello;
use crate::error::Res;
use crate::platform::lock::held;
use crate::platform::ws;
use crate::{info, warn};

/// A hub this host is dialled in to.
#[derive(Clone)]
pub struct Hub {
    pub hello: LinkHello,
    pub peer: Peer,
}

struct Known<'a> {
    app: &'a App,
    url: &'a str,
}
impl Drop for Known<'_> {
    fn drop(&mut self) {
        held(&self.app.hosts.hubs).remove(self.url);
    }
}

async fn attempt(app: &App, url: &str, token: &str) -> Res<()> {
    let (socket, _) = ws::dial(&ws_url(url, "/api/rpc"), &[], &[], Duration::from_secs(30)).await.map_err(|_| peer::lost())?;
    let peer = Peer::over(socket.into(), Some(token));
    let greeting = tokio::time::timeout(Duration::from_secs(10), peer.call::<LinkHello>("link.hello", super::hello(app)?));
    let Ok(hello) = greeting.await else {
        info!("links", "hub {url}: no answer");
        return Ok(());
    };
    let hello = hello?;
    held(&app.hosts.hubs).insert(url.to_owned(), Hub { hello: hello.clone(), peer: peer.clone() });
    let _known = Known { app, url };
    info!("links", "dialled in to hub {} at {url}", hello.name);
    let back = async {
        if let Err(e) = via_hub(app, url, &hello, &peer).await {
            warn!("links", "reaching hub {} back: {e}", hello.name);
        }
        std::future::pending::<()>().await;
    };
    tokio::select! {
        done = let_back(app, &peer, url, token, &hello.host_id) => done,
        () = peer.gone() => Ok(()),
        () = back => Ok(()),
    }
}

async fn dial_in(app: App, url: String, token: String) -> Res<()> {
    let mut backoff = Backoff::new();
    loop {
        let began = Instant::now();
        if let Err(e) = attempt(&app, &url, &token).await {
            if peer::tag(&e) == "LinkRefused" {
                warn!("links", "hub {url} refused this host: {e}");
            } else {
                info!("links", "hub {url}: can't reach it");
            }
        }
        backoff.after(began.elapsed() >= Duration::from_secs(60)).await;
    }
}

pub fn start(app: &App) {
    let Some(token) = &app.config.hub_token else {
        if !app.config.hubs.is_empty() {
            warn!("links", "--hub is given without --hub-token: not dialling in");
        }
        return;
    };
    for url in &app.config.hubs {
        crate::app::spawn("links", dial_in(app.clone(), url.clone(), token.clone()));
    }
}
