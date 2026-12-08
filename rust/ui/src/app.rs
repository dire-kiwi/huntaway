//! The page's state every view reads (an `Entity<AppState>` the views observe): the merged board (huntaway-client's,
//! live or from a fixture), the plugins, the client to call the host with, the route, the browser's stores, the tasks
//! picked with the lasso and the narrow layout's drawer. What a view changes here, every view sees.

use std::collections::BTreeSet;

use gpui::{Context, Task};
use huntaway_client::board::{Board, with_patch};
use huntaway_client::observable::Observable;
use huntaway_client::route::{Route, Router};
use huntaway_client::storage::Store;
use huntaway_client::{CallError, Client};
use serde_json::Value;

use crate::data::Plugin;

pub struct AppState {
    pub board: Board,
    pub plugins: Vec<Plugin>,
    /// The host's client; none for a fixture's board (whose changes are made here, as the host would).
    pub client: Option<Client>,
    pub router: Router,
    /// The browser's `localStorage` (natively, a file of the same keys) and its tab's `sessionStorage`.
    pub store: Store,
    pub session: Store,
    /// Whether the page is shown (`document.visibilityState`): the web build gives the browser's.
    pub visible: Observable<bool>,
    /// The time relative times count from, for screenshots; else the clock's.
    pub fixed_now: Option<i64>,
    /// Why the board couldn't load, shown in its place.
    pub error: Option<String>,
    /// The tasks picked with the lasso (`selection.ts`).
    pub picked: BTreeSet<String>,
    /// The narrow layout's sidebar drawer (`narrow.ts`'s `drawerOpenAtom`).
    pub drawer_open: bool,
    /// The window is in the narrow layout (under 700px wide): the shell sets it as it draws.
    pub narrow: bool,
    /// `admin.status` of the page's own host, read every 30 s (the sidebar's Update button).
    pub server_status: Option<Value>,
    /// G2.3/G2.4's state: the pens' tab, the stacks gathered, the graph view, New task's dialog (extras.rs). Set by the
    /// page once it has made it (rust/web's `extras::start`).
    pub extras: Option<gpui::Entity<crate::extras::Extras>>,
}

impl AppState {
    pub fn new(router: Router, store: Store, session: Store, fixed_now: Option<i64>) -> Self {
        Self {
            board: Board::default(),
            plugins: vec![],
            client: None,
            router,
            store,
            session,
            visible: Observable::new(true),
            fixed_now,
            error: None,
            picked: BTreeSet::new(),
            drawer_open: false,
            narrow: false,
            server_status: None,
            extras: None,
        }
    }

    pub fn now(&self) -> i64 {
        self.fixed_now
            .unwrap_or_else(huntaway_widgets::time::now_ms)
    }

    pub fn route(&self) -> Route {
        self.router.route()
    }

    pub fn go(&mut self, route: &Route, cx: &mut Context<Self>) {
        self.router.go(route);
        self.drawer_open = false;
        cx.notify();
    }

    /// Moves to profile `name` at the page it was last on, or its board (`switchTo`, HE-64).
    pub fn switch_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        let route = self.route();
        let active = huntaway_client::page::active_for(&self.board, &self.store, &route);
        let url =
            huntaway_client::page::switch_target(&self.board, &self.store, name, active.as_deref());
        huntaway_client::storage::ACTIVE_PROFILE.set(&self.store, Some(name));
        self.router.navigate(&url, false);
        self.drawer_open = false;
        cx.notify();
    }

    /// Opens a task (`openTask`): over a board in its panel, elsewhere its own page.
    pub fn open_task(&mut self, id: &str, cx: &mut Context<Self>) {
        self.router.open_task(id, None, false);
        self.drawer_open = false;
        cx.notify();
    }

    pub fn set_picked(&mut self, ids: impl IntoIterator<Item = String>, cx: &mut Context<Self>) {
        let next: BTreeSet<String> = ids.into_iter().collect();
        if next != self.picked {
            self.picked = next;
            cx.notify();
        }
    }

    /// `tasks.update` of a move (status, position): shown at once, and put back if the host refuses (the client's
    /// `move_task`). A fixture's board takes it at once. Answers why it failed, if it did.
    pub fn move_task(
        &mut self,
        host: &str,
        id: &str,
        patch: Value,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let Some(client) = self.client.clone() else {
            self.board = with_patch(&self.board, host, id, &patch);
            cx.notify();
            return Task::ready(Ok(()));
        };
        // Before the request: the task's event reaches every tab before the answer does (`noteMove`).
        if let Some(status) = patch["status"].as_str() {
            crate::notifier::note_move(&self.store, host, id, status);
        }
        // Shown moved at once, as the React board's optimistic move is, rather than once the client's pending move has
        // gone round its board (a frame or more later, by when the host may have answered).
        self.board = with_patch(&self.board, host, id, &patch);
        cx.notify();
        // Made now, as the React board's is in its click; the task waits for the answer.
        let moving = client.move_task(host, id, patch);
        cx.spawn(async move |_, _| moving.await.map(|_| ()).map_err(|e| error_text(&e)))
    }

    /// Calls `method` on `host`; a fixture's board answers nothing.
    pub fn call(
        &self,
        host: &str,
        method: &str,
        payload: Value,
        cx: &mut Context<Self>,
    ) -> Task<Result<Value, String>> {
        let Some(client) = self.client.clone() else {
            return Task::ready(Ok(Value::Null));
        };
        let call = client.call(host, method, payload);
        cx.spawn(async move |_, _| call.await.map_err(|e| error_text(&e)))
    }
}

/// What a failed call says to the user (`errorText`): the host's message where it gave one.
/// The page's state, for views made without it (settings, a plugin's page) to reach the drawer through.
struct Page(gpui::WeakEntity<AppState>);

impl gpui::Global for Page {}

/// Makes `app` the page's state for [`open_drawer`] (the shell does, as it's made).
pub fn set_page(app: &gpui::Entity<AppState>, cx: &mut gpui::App) {
    cx.set_global(Page(app.downgrade()));
}

/// The page's storage, for views made without the page's state (a thread's quiz drafts).
pub fn page_store(cx: &gpui::App) -> Option<huntaway_client::storage::Store> {
    let app = cx.try_global::<Page>()?.0.upgrade()?;
    Some(app.read(cx).store.clone())
}

/// The storage of the browser's tab (its `sessionStorage`), likewise (the terminal tools open).
pub fn page_session(cx: &gpui::App) -> Option<huntaway_client::storage::Store> {
    let app = cx.try_global::<Page>()?.0.upgrade()?;
    Some(app.read(cx).session.clone())
}

/// Whether the page is shown now, likewise (`useVisible`): always, where there's none.
pub fn page_visible(cx: &gpui::App) -> Observable<bool> {
    cx.try_global::<Page>()
        .and_then(|p| p.0.upgrade())
        .map_or_else(|| Observable::new(true), |a| a.read(cx).visible.clone())
}

/// Goes to `url`, a path of the board's (a link to one of its documents, DocLink's `navigate`), from a view made
/// without the page's state.
pub fn page_navigate(url: &str, cx: &mut gpui::App) {
    let Some(app) = cx.try_global::<Page>().and_then(|p| p.0.upgrade()) else {
        return;
    };
    app.read(cx).router.navigate(url, false);
    app.update(cx, |_, cx| cx.notify());
}

/// Opens a link of a Markdown text as MarkdownView's `<a>` does: a board document in the board (DocLink.tsx), any
/// other address in a new tab.
pub fn open_markdown_link(target: &huntaway_markdown::LinkTarget, cx: &mut gpui::App) {
    match target {
        huntaway_markdown::LinkTarget::Url(url) => huntaway_widgets::links::open_url(cx, url),
        huntaway_markdown::LinkTarget::Doc(doc) => page_navigate(&doc.path, cx),
        other => log::info!("a Markdown text doesn't open {other:?} here yet"),
    }
}

/// Opens the narrow layout's sidebar drawer (a page header's menu button, `MenuButton`).
pub fn open_drawer(cx: &mut gpui::App) {
    let Some(app) = cx.try_global::<Page>().and_then(|p| p.0.upgrade()) else {
        return;
    };
    app.update(cx, |a, cx| {
        a.drawer_open = true;
        cx.notify();
    });
}

/// Goes to `url` on the page's router (a view made without one: a thread's card).
pub fn navigate(url: &str, cx: &mut gpui::App) {
    if let Some(app) = cx.try_global::<Page>().and_then(|p| p.0.upgrade()) {
        app.read(cx).router.navigate(url, false);
    }
}

pub fn error_text(e: &CallError) -> String {
    match e {
        CallError::Failed(v) => v
            .get("message")
            .and_then(Value::as_str)
            .map_or_else(|| e.to_string(), str::to_owned),
        other => other.to_string(),
    }
}
