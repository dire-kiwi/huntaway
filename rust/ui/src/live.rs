//! The board of a running server, live (HE-141, G0.2): huntaway-client's sessions and board on GPUI's executors, and
//! its merged board turned into what the board view draws ([`Fixture`]) on every change. The web build connects with
//! the browser's websocket (rust/web), the native app with huntaway-client's native one.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::future::LocalBoxFuture;
use futures::stream::LocalBoxStream;
use gpui::{App, BackgroundExecutor, Entity, ForegroundExecutor};
use huntaway_client::board::Board;
use huntaway_client::client::{Client, ClientOptions};
use huntaway_client::query::{QueryOptions, QueryState};
use huntaway_client::runtime::{Connector, HttpPost, Rt, Runtime};
use huntaway_protocol::domain::Task;
use serde_json::Value;

use crate::BoardView;
use crate::data::{self, Fixture};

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

/// The board view's tasks as last made, by id, with the client's task they were made from: an unchanged task (the
/// same `Arc`) isn't converted again.
#[derive(Default)]
pub struct Converted {
    tasks: HashMap<String, (Arc<Task>, data::Task)>,
}

fn convert<T: serde::de::DeserializeOwned>(v: impl serde::Serialize) -> Option<T> {
    serde_json::from_value(serde_json::to_value(v).ok()?)
        .map_err(|e| log::warn!("the board view can't read a board object: {e}"))
        .ok()
}

/// What the board view draws, from the client's merged board and `plugins.list`'s answer; None until it has loaded.
pub fn fixture(board: &Board, plugins: &[data::Plugin], cache: &mut Converted) -> Option<Fixture> {
    if !board.loaded {
        return None;
    }
    let mut tasks = HashMap::with_capacity(board.tasks.len());
    let list: Vec<data::Task> = board
        .tasks
        .values()
        .filter_map(|t| {
            let made = match cache.tasks.remove(&t.id) {
                Some((was, made)) if Arc::ptr_eq(&was, &t.item) => made,
                _ => convert(&*t.item)?,
            };
            tasks.insert(t.id.clone(), (t.item.clone(), made.clone()));
            Some(made)
        })
        .collect();
    cache.tasks = tasks;
    Some(Fixture {
        snapshot: data::Snapshot {
            profiles: board
                .profiles
                .iter()
                .filter_map(|p| convert(&*p.item))
                .collect(),
            configs: board
                .claude_configs
                .iter()
                .filter_map(|c| convert(&*c.item))
                .collect(),
            projects: board
                .projects
                .iter()
                .filter_map(|p| convert(&*p.item))
                .collect(),
            tasks: list,
        },
        plugins: plugins.to_vec(),
    })
}

/// Follows `client`'s board into `view`, from now until the app ends: each change of the board (or of the plugins
/// the sidebar lists) draws it again. `on_change` is told of every change (the web build's title and icon).
pub fn follow(
    client: Client,
    view: Entity<BoardView>,
    mut on_change: impl FnMut(&Board) + 'static,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let mut cache = Converted::default();
        let mut plugins_query = None;
        let mut plugins: Vec<data::Plugin> = vec![];
        let board = client.board().clone();
        let mut changes: LocalBoxStream<'static, ()> =
            futures::stream::select(board.changes(), client.local_host_id().changes())
                .boxed_local();
        loop {
            // The plugins the sidebar lists: `plugins.list` on the page's own host, once it is known.
            if plugins_query.is_none()
                && let Some(host) = client.local_host_id().get()
            {
                let q = client.query(&host, "plugins.list", Value::Null, QueryOptions::default());
                changes = futures::stream::select(changes, q.state.changes()).boxed_local();
                plugins_query = Some(q);
            }
            if let Some(QueryState {
                value: Some(Ok(list)),
                ..
            }) = plugins_query.as_ref().map(|q| q.state.get())
            {
                plugins = serde_json::from_value(list).unwrap_or_default();
            }
            let now = board.get();
            on_change(&now);
            let drawn = fixture(&now, &plugins, &mut cache);
            let refused = now.authed == Some(false);
            cx.update(|cx| {
                view.update(cx, |v, cx| match drawn {
                    Some(f) => v.set_fixture(f, cx),
                    None if refused => {
                        v.set_error("The server turned this board's token down.".into(), cx)
                    }
                    None => {}
                })
            });
            if changes.next().await.is_none() {
                return;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_client::board::{HostBoard, HostPart, apply_board_event, merge_boards};
    use huntaway_client::session::{SessionState, SessionView};

    fn merged(snapshot: &Value) -> Board {
        let mut host = HostBoard::empty("h");
        for m in [
            serde_json::json!({"type": "hello", "host_id": "h", "boot": "b", "seq": 0}),
            snapshot.clone(),
        ] {
            if let Some(next) = apply_board_event(&host, &m).unwrap() {
                host = next;
            }
        }
        let part = HostPart {
            host_id: "h".into(),
            session: SessionView {
                state: SessionState::Live,
                info: None,
            },
            board: Some(host),
            entry: None,
        };
        merge_boards(&Board::default(), &[part], Some("h"), true)
    }

    #[test]
    fn draws_what_the_demo_snapshot_has_and_converts_only_what_changed() {
        let demo: Value = serde_json::from_str(crate::DEMO_FIXTURE).unwrap();
        let expected = Fixture::parse(crate::DEMO_FIXTURE).unwrap();
        let board = merged(&demo["snapshot"]);
        let mut cache = Converted::default();
        let f = fixture(&board, &expected.plugins, &mut cache).unwrap();
        let titles = |f: &Fixture| {
            f.snapshot
                .tasks
                .iter()
                .map(|t| t.title.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(titles(&f), titles(&expected));
        assert_eq!(f.snapshot.profiles[0].name, "Default");
        assert_eq!(f.snapshot.projects.len(), expected.snapshot.projects.len());
        assert_eq!(f.plugins.len(), expected.plugins.len());
        assert_eq!(cache.tasks.len(), board.tasks.len());
        // Not loaded: nothing to draw yet.
        assert!(fixture(&Board::default(), &[], &mut Converted::default()).is_none());
    }
}
