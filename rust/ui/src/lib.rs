//! Huntaway's board in GPUI (HE-141): the views the native app (src/main.rs) and the web build (rust/web, on gpui_web)
//! share, on huntaway-widgets' theme, fonts, icons and primitives and huntaway-editor's text input. It draws the board
//! as the React web UI (apps/web) does; `scripts/ui-compare.mjs` screenshots both and diffs them.
//!
//! - [`app`]: the page's state the views read ([`AppState`]): the merged board, the route, the stores.
//! - [`shell`]: the page (App.tsx): the sidebar, the route's page, the shortcuts.
//! - [`sidebar`]: the sidebar (layout/Sidebar.tsx).
//! - [`board`]: a board's columns, cards, list, toolbar, drag and drop and lasso (board/).
//! - [`model`]: what those show, worked out from the board (pure, tested).
//! - [`live`]: a server's board followed into the page; [`data`]: a fixture's.

// notifier.rs's tests write a whole task with `json!`, deeper than the macro's default limit.
#![recursion_limit = "256"]

use std::borrow::Cow;

use gpui::{
    App, AppContext, AssetSource, Bounds, Context, Entity, Render, SharedString, Window,
    WindowBounds, WindowOptions, px, size,
};
use huntaway_client::route::{MemoryHistory, Router};
use huntaway_client::storage::Store;

// G5.4: the Analytics page (its tabs and charts) and the sidebar's usage panel.
pub mod analytics;
pub mod app;
// HE-141: Asana links' picker.
pub mod asana;
pub mod asana_account;
// G3.7: the profile's assistant (its page, its Memory, Brief, Routines and Actions tabs, its tracked work).
pub mod assistant;
pub mod board;
pub mod changes;
pub mod code;
// G3.4: the composer under a task's thread.
pub mod browser;
pub mod composer;
pub mod data;
pub mod desktop;
pub mod dictation;
pub mod documents;
pub mod extras;
// G3.3: iframes over the canvas (rust/web hosts them).
pub mod clipboard;
pub mod forward_port;
pub mod frames;
pub mod graph;
pub mod guide;
// HE-148: generated images (the gallery, a task's, the thread's) and the lightbox.
pub mod images;
pub mod lanes;
// HE-141: the harnesses a new task's `!` names.
pub mod harnesses;
pub mod learning;
pub mod live;
pub mod markdown;
pub mod model;
pub mod new_project;
pub mod new_task;
pub mod notices;
pub mod notifier;
pub mod parts;
pub mod pens;
pub mod plugins;
pub mod project_chip;
pub mod project_dialogs;
pub mod push;
pub mod restart;
// G3.5: a task's review, summaries, rewinding and context.
pub mod review;
pub mod sets;
// G5.3: a project's automations (its settings' Automations section).
pub mod automations;
// G5.3: a project's workflows (its settings' Workflows section and the canvas editor), a task's workflow tabs.
pub mod workflows;
// HE-141: a project's board while its folder can't have worktrees yet.
pub mod worktree_setup;
// G5.1/G5.2: the settings pages.
pub mod settings;
pub mod shell;
pub mod sidebar;
pub mod spaces;
pub mod stacks;
// HE-141: the profile's tint, and picking it.
pub mod tint;
// G3.1: a task, open (its view, frame and slots for the thread and composer).
pub mod task;
pub mod thread;
pub mod token;
pub mod tokens;
mod vertical;
pub mod webview;

#[cfg(test)]
mod tests;

pub use app::AppState;
pub use huntaway_a11y as a11y;
pub use huntaway_widgets::theme;
pub use shell::Shell;
pub use thread::ThreadView;
pub use token::TokenScreen;

/// The demo board (`scripts/test-server.sh --demo`): `board.watch`'s snapshot and `plugins.list`.
pub const DEMO_FIXTURE: &str = include_str!("../fixtures/demo-board.json");

/// GPUI's asset source: huntaway-widgets' (the icons, the marks, the logo and the fonts), words turned to run down the
/// page (vertical.rs), and icons filled (`filled/<name>.svg`: lucide's with `fill="currentColor"`).
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        if let Some(svg) = vertical::svg(path) {
            return Ok(Some(Cow::Owned(svg.into_bytes())));
        }
        if let Some(name) = path.strip_prefix("filled/") {
            return Ok(huntaway_widgets::asset(&format!("icons/{name}")).map(|b| {
                let s =
                    String::from_utf8_lossy(b).replace("fill=\"none\"", "fill=\"currentColor\"");
                Cow::Owned(s.into_bytes())
            }));
        }
        huntaway_widgets::Assets.load(path)
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        huntaway_widgets::Assets.list(path)
    }
}

/// Loads the bundled fonts (theme::SANS and theme::MONO): the web has no system fonts, and natively the board should
/// look the same.
pub fn load_fonts(cx: &App) -> anyhow::Result<()> {
    huntaway_widgets::load_fonts(cx)
}

thread_local! {
    static MARKDOWN_READY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Sets Markdown up once for the page (its copy keys, its italic faces): the shell's pages draw it (the guide, the
/// thread, a subject's guide), not only the task page.
pub fn markdown_ready(cx: &mut App) {
    if MARKDOWN_READY.with(|r| r.replace(true)) {
        return;
    }
    huntaway_markdown::init(cx);
    huntaway_markdown::select::set_copier(|text, cx| clipboard::copy_text(cx, text));
    if let Err(e) = huntaway_markdown::load_fonts(cx) {
        log::error!("failed to load Markdown's fonts: {e:#}");
    }
}

/// Sets up what the views need: the widgets (fonts, focus keys) and the text input's keys.
pub fn init(cx: &mut App) {
    huntaway_widgets::init(cx);
    huntaway_editor::bind_keys(cx);
    huntaway_editor::code::bind_code_keys(cx);
}

/// The page's state for a board drawn from `fixture` (no server), on a history of its own.
pub fn fixture_state(fixture: data::Fixture, now_ms: Option<i64>) -> AppState {
    let mut state = AppState::new(
        Router::new(std::rc::Rc::new(MemoryHistory::new("/"))),
        Store::memory(),
        Store::memory(),
        now_ms,
    );
    state.board = fixture.board;
    state.plugins = fixture.plugins;
    state
}

/// Opens the board's window (on the web, the page's canvas) on `state`, and answers the shell.
pub fn open_app_window(cx: &mut App, state: AppState) -> Entity<Shell> {
    open_window(cx, move |window, cx| {
        let app = cx.new(|_| state);
        Shell::new(app, window, cx)
    })
}

/// Opens a window (on the web, the page's canvas) showing the view `build` makes, with the widgets set up. The view is
/// laid out in [`huntaway_a11y::root`], so each frame's accessibility tree starts with it.
pub fn open_window<V: Render + 'static>(
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> Entity<V> {
    init(cx);
    let bounds = Bounds::centered(None, size(px(1600.), px(900.)), cx);
    let mut view = None;
    let window = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let inner = cx.new(|cx| build(window, cx));
                view = Some(inner.clone());
                cx.new(|_| WindowRoot(inner.into()))
            },
        )
        .expect("failed to open the window");
    cx.activate(true);
    let _ = window;
    view.expect("the window was just opened")
}

/// A window's root: its view, in the accessibility tree's root, with what moves the window (HE-140).
struct WindowRoot(gpui::AnyView);

impl Render for WindowRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        window_root(self.0.clone())
    }
}

/// What a window's root draws: `view`, in the accessibility tree's root, after `window_controls`' start of a frame. Tab
/// goes through the window's tab stops, but on the web, where the page's goes through the accessibility mirror.
pub fn window_root(view: impl gpui::IntoElement) -> impl gpui::IntoElement {
    use gpui::{ParentElement as _, Styled as _};
    let root = gpui::div()
        .size_full()
        .child(huntaway_widgets::window_controls::surface())
        .child(view);
    huntaway_a11y::root(if cfg!(target_family = "wasm") {
        root
    } else {
        huntaway_widgets::focus::tab_navigation(root)
    })
}
