//! R7.13: the plugins as the composition root starts them (apps/server/src/plugins/Plugins.ts's layer): the Node plugin
//! host of this checkout (`huntaway_mcp::plugins`), its questions answered by the board's services, the two that need
//! the server's own here ([`ServerLinks`]: its address for links, and sending to a task through the runs area).

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use futures_util::future::BoxFuture;
use huntaway_board::Fail;
use huntaway_mcp::plugins::{
    BoardLinks, Failure, HostCommand, HostFacts, Plugins, Services, board_url_of,
};
use huntaway_mcp::servers::McpServers;
use huntaway_protocol::errors::RpcError;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::service::{RefusedReason, RunsError};
use huntaway_store::rows::task::MessageSource;

use crate::rpc::Server;

/// The server's side of the board's services.
pub struct ServerLinks {
    server: Arc<Server>,
    /// The port it listens on (the bound one: a test server's `--port 0` would make every link `:0`).
    port: Arc<AtomicU16>,
}

impl BoardLinks for ServerLinks {
    fn board_url(&self) -> String {
        let public = self
            .server
            .board
            .host_settings()
            .ok()
            .and_then(|s| s.public_url);
        board_url_of(public.as_deref(), self.port.load(Ordering::Relaxed))
    }

    fn send_to_task(&self, task: String, text: String) -> BoxFuture<'static, Result<(), Failure>> {
        let server = self.server.clone();
        Box::pin(async move {
            let Some(runs) = server.runs() else {
                return Err(Failure::new("unavailable", "this host runs no agents"));
            };
            match runs
                .runs
                .send(&task, Outgoing::new(text, MessageSource::Board))
                .await
            {
                Ok(_) => Ok(()),
                Err(RunsError::Board(Fail::Error(RpcError::NotFound { .. }))) => {
                    Err(Failure::not_found(format!("task {task} is gone")))
                }
                Err(RunsError::Refused(r)) if r.reason == RefusedReason::NoAgents => {
                    Err(Failure::new("unavailable", r.detail))
                }
                Err(RunsError::Refused(r)) => Err(Failure::new("conflict", r.detail)),
                Err(e) => Err(Failure::failed(e.first_line())),
            }
        })
    }
}

/// Starts this checkout's plugin host (with `notes` on a demo board), the plugins in it, and their MCP servers on
/// `servers`; gives them to the server. `port` is the one the server listens on.
pub async fn start(server: &Arc<Server>, servers: &Arc<McpServers>, port: Arc<AtomicU16>) {
    let checkout = server
        .config
        .source_dir
        .clone()
        .or_else(huntaway_platform::config::this_checkout)
        .unwrap_or_else(|| ".".into());
    let command = HostCommand::of_checkout(&checkout, server.config.demo);
    let facts = HostFacts {
        root: server.config.data_dir.clone(),
        host_id: server.identity.host_id.clone(),
        host_name: server.identity.host_name.clone(),
    };
    let services = Arc::new(Services {
        db: server.db.clone(),
        events: server.events.clone(),
        links: Arc::new(ServerLinks {
            server: server.clone(),
            port,
        }),
    });
    let plugins = Plugins::start(&command, &facts, services, servers).await;
    server.set_plugins(plugins);
}
