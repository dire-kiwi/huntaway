//! This host as a host of other hubs (`--hub URL[,URL] --hub-token T`; apps/server/src/hosts/Hubs.ts,
//! docs/plan/08-hosts.md, dial-in): for each hub a control connection to its `/api/rpc` with the hub token (a session
//! of `link` alone there), `link.hello`, then `link.attach` held open. For each `OpenStream` the hub sends, this host
//! dials the hub's `/api/link/stream/<id>` and pipes it to its own `path`, with the session the hub asked for sealed under
//! this host's own token. Back-off doubles to 30 s and resets only after a connection that lasted a minute. A hub in the
//! mesh is registered as a link of this host's too (`Connections::via_hub`) while the connection lasts, if it lets this
//! host reach it back.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_protocol::contracts::{LINK_HEADER, LinkHello, OpenStream, SESSION_HEADER};

use crate::connections::{Connections, LASTED, Task, stream_path};
use crate::peer::PeerClient;
use crate::pipe::{PipeOptions, SPLIT_AT, dial, pipe, speaks_rpc, ws_url};
use crate::seal;

/// A hub this host is connected to: what it said, and its client.
#[derive(Clone)]
pub struct Hub {
    pub url: String,
    pub hello: LinkHello,
    pub client: Arc<PeerClient>,
}

pub struct Hubs {
    conns: Arc<Connections>,
    hubs: Mutex<HashMap<String, Hub>>,
}

impl Hubs {
    pub fn new(conns: Arc<Connections>) -> Arc<Hubs> {
        Arc::new(Hubs {
            conns,
            hubs: Mutex::default(),
        })
    }

    /// The hubs this host is connected to now, which said hello.
    pub fn connected(&self) -> Vec<Hub> {
        self.hubs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Dials every hub in `urls` with `hub_token`, now that the server listens at `local` (`http://host:port`): the
    /// tasks end when the returned handles are dropped.
    pub fn start(
        self: &Arc<Self>,
        local: &str,
        urls: &[String],
        hub_token: Option<&str>,
    ) -> Vec<Task> {
        self.conns.listening(local);
        let Some(token) = hub_token else {
            if !urls.is_empty() {
                tracing::warn!(
                    module = "hosts",
                    "--hub is given without --hub-token: not dialling in"
                );
            }
            return vec![];
        };
        urls.iter()
            .map(|url| {
                let me = self.clone();
                let (local, url, token) = (
                    local.to_owned(),
                    url.trim_end_matches('/').to_owned(),
                    token.to_owned(),
                );
                Task(
                    tokio::spawn(async move { me.dial_loop(local, url, token).await })
                        .abort_handle(),
                )
            })
            .collect()
    }

    async fn dial_loop(self: Arc<Self>, local: String, url: String, token: String) {
        let mut backoff = Duration::from_secs(1);
        loop {
            let started = tokio::time::Instant::now();
            if let Err(why) = self.attempt(&local, &url, &token).await {
                tracing::info!(module = "hosts", "hub {url}: {why}");
            }
            backoff = if started.elapsed() >= LASTED {
                Duration::from_secs(1)
            } else {
                (backoff * 2).min(Duration::from_secs(30))
            };
            tokio::time::sleep(backoff).await;
        }
    }

    /// One connection to the hub at `url`, until it ends.
    async fn attempt(&self, local: &str, url: &str, token: &str) -> Result<(), String> {
        let end = dial(&ws_url(url, "/api/rpc"), &[])
            .await
            .map_err(|_| "can't reach it".to_owned())?;
        let client = Arc::new(PeerClient::over(end, token));
        let mine = (self.conns.parts.hello)();
        let theirs = tokio::time::timeout(
            Duration::from_secs(10),
            client.call::<_, LinkHello>("link.hello", &mine),
        )
        .await
        .map_err(|_| "no answer".to_owned())?;
        let theirs = match theirs {
            Ok(h) => h,
            Err(e) if e.tag() == Some("LinkRefused") => {
                tracing::warn!(
                    module = "hosts",
                    "hub {url} refused this host: {}",
                    e.reason()
                );
                return Ok(());
            }
            Err(_) => return Err("can't reach it".into()),
        };
        self.hubs.lock().unwrap_or_else(|e| e.into_inner()).insert(
            url.to_owned(),
            Hub {
                url: url.to_owned(),
                hello: theirs.clone(),
                client: client.clone(),
            },
        );
        tracing::info!(
            module = "hosts",
            "dialled in to hub {} at {url}",
            theirs.name
        );
        let result = self
            .attached(local, url, token, &theirs, &mine, &client)
            .await;
        self.hubs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(url);
        client.close().await;
        result
    }

    async fn attached(
        &self,
        local: &str,
        url: &str,
        token: &str,
        theirs: &LinkHello,
        mine: &LinkHello,
        client: &Arc<PeerClient>,
    ) -> Result<(), String> {
        // Registered as a `hub` link while this connection lasts, if it lets this host reach it back.
        let via_hub = {
            let conns = self.conns.clone();
            let (url, theirs, client) = (url.to_owned(), theirs.clone(), client.clone());
            tokio::spawn(async move {
                let registration = conns.via_hub(&url, &theirs, client).await;
                std::future::pending::<()>().await;
                drop(registration);
            })
        };
        let _via_hub = Task(via_hub.abort_handle());
        let mut requests = client
            .stream("link.attach", mine)
            .await
            .map_err(|e| e.reason())?;
        let mut answers = Vec::new();
        let ended = loop {
            tokio::select! {
                request = requests.next() => match request {
                    Some(Ok(value)) => {
                        let Ok(request) = serde_json::from_value::<OpenStream>(value) else { continue };
                        let (conns, local, url, token, hub) =
                            (self.conns.clone(), local.to_owned(), url.to_owned(), token.to_owned(), theirs.host_id.clone());
                        answers.retain(|t: &Task| !t.0.is_finished());
                        answers.push(Task(tokio::spawn(async move {
                            answer(&conns, &local, &url, &token, &hub, request).await
                        }).abort_handle()));
                    }
                    Some(Err(e)) if e.tag() == Some("LinkRefused") => {
                        tracing::warn!(module = "hosts", "hub {url} refused this host: {}", e.reason());
                        break Ok(());
                    }
                    Some(Err(e)) => break Err(e.reason()),
                    None => break Ok(()),
                },
                _ = client.closed() => break Err("lost it".to_owned()),
            }
        };
        drop(answers);
        ended
    }
}

/// One socket the hub asked for, piped until either end closes.
async fn answer(
    conns: &Connections,
    local: &str,
    url: &str,
    token: &str,
    hub: &str,
    request: OpenStream,
) {
    if !stream_path(&request.path) {
        return;
    }
    let sealed = seal::seal(&conns.parts.token, &request.session);
    let Ok(here) = dial(
        &ws_url(local, &request.path),
        &[(LINK_HEADER, hub), (SESSION_HEADER, &sealed)],
    )
    .await
    else {
        return;
    };
    let bearer = format!("Bearer {token}");
    let Ok(there) = dial(
        &ws_url(url, &format!("/api/link/stream/{}", request.id)),
        &[("authorization", &bearer)],
    )
    .await
    else {
        return;
    };
    let split = speaks_rpc(&request.path).then_some(SPLIT_AT);
    pipe(there, here, PipeOptions { split }).await;
}
