//! Huntaway's board in GPUI (HE-141): the views and data the native app (src/main.rs) and the web build (rust/web, on
//! gpui_web) share, on huntaway-widgets' theme, fonts, icons and primitives. It draws the board as the React web UI
//! (apps/web) does; `scripts/ui-compare.mjs` screenshots both and diffs them.

use std::borrow::Cow;

use gpui::{
    App, AppContext, AssetSource, Bounds, Context, Entity, Render, SharedString, Window,
    WindowBounds, WindowOptions, px, size,
};

pub mod board;
pub mod data;
pub mod extras;
pub mod graph;
pub mod live;
// G3.1: a task, open (its view, frame and slots for the thread and composer).
pub mod new_task;
pub mod pens;
pub mod sets;
pub mod task;
// G5.1/G5.2: the settings pages.
pub mod settings;
pub mod stacks;
pub mod token;
pub mod tokens;
mod vertical;

pub use board::BoardView;
pub use huntaway_widgets::theme;
pub use token::TokenScreen;

/// The demo board (`scripts/test-server.sh --demo`): `board.watch`'s snapshot and `plugins.list`.
pub const DEMO_FIXTURE: &str = include_str!("../fixtures/demo-board.json");

/// GPUI's asset source: huntaway-widgets' (the icons, the marks, the logo and the fonts), and words turned to run down
/// the page (vertical.rs).
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        if let Some(svg) = vertical::svg(path) {
            return Ok(Some(Cow::Owned(svg.into_bytes())));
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

/// Opens the board's window (on the web, the page's canvas) showing `fixture` (`None`: loading, until
/// [`BoardView::set_fixture`]). `now_ms` fixes the time the relative
/// times count from, for comparing screenshots; `None` is the clock's.
pub fn open_board_window(
    cx: &mut App,
    fixture: Option<data::Fixture>,
    now_ms: Option<i64>,
) -> Entity<BoardView> {
    open_window(cx, |_, _| BoardView::new(fixture, now_ms))
}

/// Opens a window (on the web, the page's canvas) showing the view `build` makes, with the widgets set up.
pub fn open_window<V: Render + 'static>(
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> Entity<V> {
    huntaway_widgets::init(cx);
    let bounds = Bounds::centered(None, size(px(1600.), px(900.)), cx);
    let window = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| build(window, cx)),
        )
        .expect("failed to open the window");
    cx.activate(true);
    window
        .update(cx, |_, _, cx| cx.entity())
        .expect("the window was just opened")
}
