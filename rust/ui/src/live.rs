//! The board of a running server, live (HE-141, G0.2): huntaway-client's sessions and board on GPUI's executors, and
//! its merged board put in the page's [`AppState`] on every change, which the views draw. The web build connects with
//! the browser's websocket (rust/web), the native app with huntaway-client's native one.

use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt;
use futures::future::LocalBoxFuture;
use futures::stream::LocalBoxStream;
use gpui::{App, BackgroundExecutor, Entity, ForegroundExecutor};
use huntaway_client::board::Board;
use huntaway_client::client::{Client, ClientOptions};
use huntaway_client::query::{QueryOptions, QueryState};
use huntaway_client::runtime::{Connector, HttpPost, Rt, Runtime};
use serde_json::Value;

use crate::app::AppState;
use crate::data::Plugin;

/// huntaway-client's runtime on GPUI's executors: its loops on the foreground (they touch the views' models), its
/// timers on the background executor's.
pub struct GpuiRuntime {
    foreground: ForegroundExecutor,
    background: BackgroundExecutor,
}

impl GpuiRuntime {
    pub fn shared(cx: &App) -> Rt {
        Rc::new(GpuiRuntime {
            foreground: cx.foreground_executor().clone(),
            background: cx.background_executor().clone(),
        })
    }
}

impl Runtime for GpuiRuntime {
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        self.foreground.spawn(task).detach();
    }

    fn sleep(&self, duration: Duration) -> LocalBoxFuture<'static, ()> {
        let timer = self.background.timer(duration);
        Box::pin(timer)
    }

    fn now_ms(&self) -> i64 {
        web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64)
    }
}

/// The platform's websockets and HTTP fallback.
pub fn platform(rt: &Rt) -> (Rc<dyn Connector>, Rc<dyn HttpPost>) {
    #[cfg(target_family = "wasm")]
    {
        let _ = rt;
        (
            Rc::new(huntaway_client::web::WebConnector),
            Rc::new(huntaway_client::web::WebHttp),
        )
    }
    #[cfg(not(target_family = "wasm"))]
    {
        huntaway_client::native::platform(rt.clone())
    }
}

/// A client of the server whose RPC is at `server_url` (`ws(s)://…/api/rpc`), with `token`.
pub fn connect(cx: &App, server_url: String, token: Option<String>) -> Client {
    let rt = GpuiRuntime::shared(cx);
    let (connector, http) = platform(&rt);
    Client::new(
        rt,
        connector,
        ClientOptions {
            server_url,
            token,
            http: Some(http),
        },
    )
}

/// Follows `client`'s board into `app`, from now until the app ends: each change of the board, of the plugins the
/// sidebar lists, or of the host's `admin.status` (the Update button) draws it again. `on_change` is told of every
/// change of the board (the web build's title and icon).
pub fn follow(
    client: Client,
    app: Entity<AppState>,
    mut on_change: impl FnMut(&Board) + 'static,
    cx: &mut App,
) {
    app.update(cx, |a, _| a.client = Some(client.clone()));
    crate::task::open_tools::start(&client, app.read(cx).session.clone(), cx);
    cx.spawn(async move |cx| {
        let mut queries = None;
        let board = client.board().clone();
        let mut changes: LocalBoxStream<'static, ()> =
            futures::stream::select(board.changes(), client.local_host_id().changes())
                .boxed_local();
        loop {
            // The plugins the sidebar lists and the host's status: asked of the page's own host, once it is known.
            if queries.is_none()
                && let Some(host) = client.local_host_id().get()
            {
                let plugins =
                    client.query(&host, "plugins.list", Value::Null, QueryOptions::default());
                let status = client.query(
                    &host,
                    "admin.status",
                    Value::Null,
                    QueryOptions {
                        refresh: Some(Duration::from_secs(30)),
                        focus: true,
                    },
                );
                changes = futures::stream::select(
                    changes,
                    futures::stream::select(plugins.state.changes(), status.state.changes()),
                )
                .boxed_local();
                queries = Some((plugins, status));
            }
            let answer = |q: &huntaway_client::query::Query| match q.state.get() {
                QueryState {
                    value: Some(Ok(v)), ..
                } => Some(v),
                _ => None,
            };
            let plugins: Option<Vec<Plugin>> = queries
                .as_ref()
                .and_then(|(p, _)| answer(p))
                .and_then(|v| serde_json::from_value(v).ok());
            let status = queries.as_ref().and_then(|(_, s)| answer(s));
            let now = board.get();
            on_change(&now);
            let refused = now.authed == Some(false);
            cx.update(|cx| {
                app.update(cx, |a, cx| {
                    a.board = now;
                    if let Some(p) = plugins {
                        a.plugins = p;
                    }
                    a.server_status = status;
                    a.error = refused.then(|| "The server turned this board's token down.".into());
                    cx.notify();
                })
            });
            if changes.next().await.is_none() {
                return;
            }
        }
    })
    .detach();
}
