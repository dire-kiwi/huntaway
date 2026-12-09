//! The app's windows (apps/desktop/src/main/Windows.ts): each shows the board of the server [`Servers`] finds or
//! starts, the progress page while it waits for one (at once when this app is starting it, else after 300 ms), and the
//! error page when there is none, keeping where it was for when it loads the board again. A server that comes back
//! (or Retry) loads the board again in every window on the progress or error page. Closing the last window quits the
//! app, stopping the server started here first (the progress page says so meanwhile). Its windows have no title
//! bar of the system's: [`crate::title_bar`] frames them (HE-140).
//!
//! What the Electron app does that this one doesn't (docs/plan/rust/02-ui.md, The desktop app): the `<webview>`
//! browser pane (a task's browser is the host's stream, as on every other client), frames (plugin pages, HTML pages
//! and documents offer to open in the system browser, as natively everywhere: `huntaway_ui::frames::available` is
//! false), the tray and menu, the dock badge, notifications, deep links and "Open in new window" (the UI keeps the
//! page's state once for the process: The window's title bar, there). Its own package's update is
//! [`crate::update`]'s: [`show_updating`] and [`show_restored`] are its windows' part.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, IntoElement, Pixels, Render, Subscription,
    Window, WindowBounds, WindowHandle, WindowOptions, div, prelude::*, px, size,
};
use huntaway_client::route::{MemoryHistory, Router};
use huntaway_client::storage::{FileStore, Store};
use huntaway_client::{Client, auth, page as board_page};
use huntaway_ui::{AppState, Shell, TokenScreen};
use huntaway_widgets::window_controls;

use crate::config::Desktop;
use crate::pages::{ErrorAction, ErrorPage, ProgressPage, ProgressState};
use crate::servers::{News, Servers, Target, Unavailable};
use crate::title_bar::{self, TitleBar};

/// How long a window waiting for its server waits before it shows the progress page: one there already loads the
/// board without it. One this app is starting shows it at once.
const PROGRESS_AFTER: Duration = Duration::from_millis(300);

/// What the windows share: the servers, the page's storage, and what the progress page says the app is doing.
pub struct Shared {
    pub servers: Servers,
    pub store: Store,
    pub heading: RefCell<String>,
    pub windows: RefCell<Vec<WindowHandle<DesktopWindow>>>,
    /// Quitting: the server is being stopped.
    pub quitting: RefCell<bool>,
}

impl Shared {
    fn progress_state(&self) -> ProgressState {
        let s = self.servers.startup();
        ProgressState {
            heading: self.heading.borrow().clone(),
            step: s.view.step,
            detail: s.view.detail,
            share: s.view.share,
            log: s.log,
        }
    }

    /// `f` on each open window.
    fn each(
        &self,
        cx: &mut App,
        f: impl Fn(&mut DesktopWindow, &mut Window, &mut Context<DesktopWindow>),
    ) {
        let open: Vec<gpui::WindowId> = cx.windows().iter().map(|h| h.window_id()).collect();
        self.windows
            .borrow_mut()
            .retain(|w| open.contains(&w.window_id()));
        let windows: Vec<_> = self.windows.borrow().clone();
        for w in windows {
            let _ = w.update(cx, |d, window, cx| f(d, window, cx));
        }
    }
}

/// The board in a window: huntaway-ui's shell, or the token screen while the host refuses the token.
pub struct BoardView {
    pub shell: Entity<Shell>,
    pub client: Client,
    token: Option<Entity<TokenScreen>>,
    _sign_in: Option<Subscription>,
}

impl BoardView {
    fn set_refused(
        &mut self,
        refused: bool,
        store: &Store,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if refused == self.token.is_some() {
            return;
        }
        if !refused {
            self.token = None;
            self._sign_in = None;
            cx.notify();
            return;
        }
        let screen = cx.new(|cx| TokenScreen::new(window, cx));
        let (client, store) = (self.client.clone(), store.clone());
        self._sign_in = Some(cx.subscribe(
            &screen,
            move |_, _, huntaway_ui::token::SignIn(token), _| auth::sign_in(&client, &store, token),
        ));
        self.token = Some(screen);
        cx.notify();
    }
}

impl Render for BoardView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &self.token {
            Some(screen) => div().size_full().child(screen.clone()),
            None => div().size_full().child(self.shell.clone()),
        }
    }
}

/// What a window shows.
pub enum Showing {
    /// Nothing yet (for up to 300 ms, waiting on a server already there).
    Blank,
    Progress(Entity<ProgressPage>),
    Error(Entity<ErrorPage>),
    Board(Entity<BoardView>),
}

pub struct DesktopWindow {
    pub shared: Rc<Shared>,
    pub showing: Showing,
    /// The board's page this window shows, or is to show once it can (a path: "/" for the home page).
    pub wanted: String,
    /// Counts the loads, so that an older one's answer is dropped.
    loads: u64,
}

impl DesktopWindow {
    pub fn new(shared: Rc<Shared>, wanted: String) -> Self {
        Self {
            shared,
            showing: Showing::Blank,
            wanted,
            loads: 0,
        }
    }

    fn on_app_page(&self) -> bool {
        matches!(self.showing, Showing::Progress(_) | Showing::Error(_))
    }

    /// Shows the progress page (which follows the start from then on).
    pub fn show_progress(&mut self, cx: &mut Context<Self>) {
        let state = self.shared.progress_state();
        match &self.showing {
            Showing::Progress(p) => p.update(cx, |p, cx| p.set(state, cx)),
            _ => {
                self.showing = Showing::Progress(cx.new(|_| ProgressPage::new(state)));
                cx.notify();
            }
        }
    }

    /// Shows the error page for `error`.
    pub fn show_error(&mut self, error: &Unavailable, cx: &mut Context<Self>) {
        let mut page = ErrorPage::new(
            error.title.clone(),
            error.message.clone(),
            error.backup.clone(),
            self.shared.servers.log(),
            self.shared
                .servers
                .desktop()
                .config_path
                .display()
                .to_string(),
        );
        let shared = self.shared.clone();
        page.on_action(move |action, _, cx| {
            if action == ErrorAction::SkipBackup {
                shared.servers.skip_backup_once();
            }
            // After this window's update, which reloading it updates again.
            let shared = shared.clone();
            cx.defer(move |cx| reload_errored(&shared, cx));
        });
        self.showing = Showing::Error(cx.new(|_| page));
        cx.notify();
    }

    /// Loads the board from the server there is (found or started), or the error page.
    pub fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loads += 1;
        let at = self.loads;
        if self.shared.servers.starting() {
            self.show_progress(cx);
        } else {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(PROGRESS_AFTER).await;
                let _ = this.update(cx, |w, cx| {
                    if w.loads == at && matches!(w.showing, Showing::Blank) {
                        w.show_progress(cx);
                    }
                });
            })
            .detach();
        }
        let servers = self.shared.servers.clone();
        let found = cx.background_spawn(async move { servers.resolve() });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            let _ = this.update_in(cx, |w, window, cx| {
                if w.loads != at || *w.shared.quitting.borrow() {
                    return;
                }
                match found {
                    Ok(target) => w.show_board(&target, window, cx),
                    Err(e) => w.show_error(&e, cx),
                }
            });
        })
        .detach();
    }

    /// The board of `target` in this window, at the page it wants.
    fn show_board(&mut self, target: &Target, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.shared.store.clone();
        let token = auth::initial_token(
            &store,
            Some(target.token.as_str()).filter(|t| !t.is_empty()),
        );
        let router = Router::new(Rc::new(MemoryHistory::new(&self.wanted)));
        let state = AppState::new(router.clone(), store.clone(), Store::memory(), None);
        let app = cx.new(|_| state);
        let shell = cx.new(|cx| Shell::new(app.clone(), window, cx));
        let client = huntaway_ui::live::connect(
            cx,
            huntaway_client::runtime::rpc_ws_url(&target.base),
            token,
        );
        auth::start(&client, &store);
        // G2.3/G2.4's extras (pens, stacks, the graph, New task), as the web build gives the shell them.
        let extras = cx.new(|_| huntaway_ui::extras::Extras::new(Some(client.clone()), None));
        app.update(cx, |a, cx| {
            a.extras = Some(extras.clone());
            cx.observe(&extras, |_, _, cx| cx.notify()).detach();
        });
        huntaway_ui::extras::Extras::follow(&extras, client.clone(), cx);
        let view = cx.new(|_| BoardView {
            shell,
            client: client.clone(),
            token: None,
            _sign_in: None,
        });
        let handle = window.window_handle();
        let async_cx = cx.to_async();
        let (weak, store2) = (view.downgrade(), store.clone());
        huntaway_ui::live::follow(
            client,
            app,
            move |board| {
                let refused = board.authed == Some(false);
                let active = board_page::active_for(board, &store2, &router.route());
                let count = if board_page::shows_count(&store2) {
                    board_page::attention_count(board)
                } else {
                    0
                };
                let title = board_page::title(board, active.as_deref(), count);
                let (weak, store) = (weak.clone(), store2.clone());
                let _ = handle.update(&mut async_cx.clone(), move |_, window, cx| {
                    window.set_window_title(&title);
                    let _ = weak.update(cx, |v, cx| v.set_refused(refused, &store, window, cx));
                });
            },
            cx,
        );
        self.showing = Showing::Board(view);
        cx.notify();
    }
}

impl Render for DesktopWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().size_full().bg(gpui::rgb(0x0b0b0e));
        let page = match &self.showing {
            Showing::Blank => root.child(window_controls::strip()),
            Showing::Progress(p) => root.child(p.clone()),
            Showing::Error(e) => root.child(e.clone()),
            Showing::Board(b) => root.child(b.clone()),
        };
        let shared = self.shared.clone();
        let close: title_bar::Close = Rc::new(move |window, cx| {
            if should_close(&shared, window, cx) {
                window.remove_window();
            }
        });
        title_bar::frame(page, close, window, cx)
    }
}

/// Loads the board again in every window on the error or progress page: the server is there now, or Retry.
fn reload_errored(shared: &Rc<Shared>, cx: &mut App) {
    shared.each(cx, |w, window, cx| {
        if w.on_app_page() {
            w.load(window, cx)
        }
    });
}

/// `<config dir>/window.json`: the last window's place, for the next start.
fn window_file(desktop: &Desktop) -> PathBuf {
    desktop.config_dir.join("window.json")
}

fn saved_bounds(desktop: &Desktop) -> Option<Bounds<Pixels>> {
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(window_file(desktop)).ok()?).ok()?;
    let n = |k: &str| {
        v.get(k)
            .and_then(serde_json::Value::as_f64)
            .map(|n| n as f32)
    };
    let (w, h) = (n("width")?, n("height")?);
    (w >= 400. && h >= 300.).then(|| Bounds {
        origin: gpui::point(px(n("x").unwrap_or(0.)), px(n("y").unwrap_or(0.))),
        size: size(px(w), px(h)),
    })
}

fn save_bounds(desktop: &Desktop, bounds: Bounds<Pixels>) {
    let v = serde_json::json!({
        "x": f32::from(bounds.origin.x), "y": f32::from(bounds.origin.y),
        "width": f32::from(bounds.size.width), "height": f32::from(bounds.size.height),
    });
    let _ = std::fs::create_dir_all(&desktop.config_dir);
    let _ = std::fs::write(window_file(desktop), v.to_string());
}

/// Whether `window`, asked to close, does. The last one doesn't: the app quits, stopping the server it started first.
fn should_close(shared: &Rc<Shared>, window: &mut Window, cx: &mut App) -> bool {
    save_bounds(shared.servers.desktop(), window.bounds());
    if cx.windows().len() > 1 {
        return true;
    }
    // After this window's update, as its progress page is another.
    let shared = shared.clone();
    cx.defer(move |cx| quit(&shared, cx));
    false
}

/// Opens a window on page `at` of the board.
pub fn open_window(shared: &Rc<Shared>, at: String, cx: &mut App) {
    let desktop = shared.servers.desktop().clone();
    let bounds = saved_bounds(&desktop)
        .unwrap_or_else(|| Bounds::centered(None, size(px(1440.), px(900.)), cx));
    let options = title_bar_of(&desktop).options(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        app_id: Some("huntaway-desktop".into()),
        window_min_size: Some(size(px(900.), px(600.))),
        ..Default::default()
    });
    let shared2 = shared.clone();
    let opened = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| {
            let mut w = DesktopWindow::new(shared2.clone(), at);
            w.load(window, cx);
            w
        });
        window.on_window_should_close(cx, move |window, cx| should_close(&shared2, window, cx));
        view
    });
    match opened {
        Ok(handle) => shared.windows.borrow_mut().push(handle),
        Err(e) => eprintln!("couldn't open a window: {e:#}"),
    }
    cx.activate(true);
}

/// Quits the app: the server started here is stopped first (SIGTERM, SIGKILL after 10 seconds), with the progress
/// page saying so.
pub fn quit(shared: &Rc<Shared>, cx: &mut App) {
    if shared.quitting.replace(true) {
        return;
    }
    if !shared.servers.running() {
        cx.quit();
        return;
    }
    *shared.heading.borrow_mut() = "Quitting Huntaway".into();
    let servers = shared.servers.clone();
    let stopping = cx.background_spawn(async move { servers.quit() });
    shared.each(cx, |w, _, cx| w.show_progress(cx));
    cx.spawn(async move |cx| {
        stopping.await;
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// An update installed: every window shows the progress page under `heading` while the server started here stops and
/// the new app starts (as quitting does; the windows' boards go).
pub fn show_updating(shared: &Rc<Shared>, heading: &str, cx: &mut App) {
    shared.quitting.replace(true);
    *shared.heading.borrow_mut() = heading.to_owned();
    shared.each(cx, |w, _, cx| w.show_progress(cx));
}

/// The new app didn't start and this one goes on: every window loads its board again (the server is started again).
pub fn show_restored(shared: &Rc<Shared>, cx: &mut App) {
    shared.quitting.replace(false);
    *shared.heading.borrow_mut() = "Starting Huntaway".into();
    shared.each(cx, |w, window, cx| w.load(window, cx));
}

/// What the servers' threads tell the windows, on GPUI's foreground.
pub fn follow_news(shared: &Rc<Shared>, mut news: mpsc::UnboundedReceiver<News>, cx: &mut App) {
    let shared = shared.clone();
    cx.spawn(async move |cx| {
        while let Some(n) = news.next().await {
            cx.update(|cx| match &n {
                News::Startup(_) => shared.each(cx, |w, _, cx| {
                    if matches!(w.showing, Showing::Progress(_)) {
                        w.show_progress(cx)
                    }
                }),
                News::Starting(true) => shared.each(cx, |w, _, cx| {
                    if matches!(w.showing, Showing::Blank) {
                        w.show_progress(cx)
                    }
                }),
                News::Starting(false) => {}
                News::Up => reload_errored(&shared, cx),
                News::Down(e) => shared.each(cx, |w, _, cx| w.show_error(e, cx)),
            });
        }
    })
    .detach();
}

fn title_bar_of(desktop: &Desktop) -> TitleBar {
    TitleBar::new(std::env::consts::OS, desktop.desktop_env.as_deref())
}

/// The app's state for `desktop`, with the servers' news going to the windows. The page's storage is `store`, else
/// `<config dir>/storage.json` (the React app's `localStorage` keys).
pub fn start(desktop: Desktop, store: Option<Store>, cx: &mut App) -> Rc<Shared> {
    title_bar::install(title_bar_of(&desktop), cx);
    let (tx, rx) = mpsc::unbounded();
    let store = store.unwrap_or_else(|| {
        Store::new(Rc::new(FileStore::open(
            desktop.config_dir.join("storage.json"),
        )))
    });
    let servers = Servers::new(desktop, move |n| {
        let _ = tx.unbounded_send(n);
    });
    let shared = Rc::new(Shared {
        servers,
        store,
        heading: RefCell::new("Starting Huntaway".into()),
        windows: RefCell::new(vec![]),
        quitting: RefCell::new(false),
    });
    follow_news(&shared, rx, cx);
    shared
}
