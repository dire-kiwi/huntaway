//! Huntaway's board in GPUI (HE-141): the views, theme and data the native app (src/main.rs) and the web build
//! (rust/web, on gpui_web) share. It draws the board as the React web UI (apps/web) does; `scripts/ui-compare.mjs`
//! screenshots both and diffs them.

use std::borrow::Cow;

use gpui::{
    App, AppContext, AssetSource, Bounds, Entity, SharedString, WindowBounds, WindowOptions, px,
    size,
};

pub mod board;
pub mod data;
pub mod live;
pub mod theme;
mod vertical;

pub use board::BoardView;

/// The demo board (`scripts/test-server.sh --demo`): `board.watch`'s snapshot and `plugins.list`.
pub const DEMO_FIXTURE: &str = include_str!("../fixtures/demo-board.json");

/// Everything in assets/, embedded by build.rs: `(path, bytes)`.
static ASSETS: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/assets.rs"));

fn asset(path: &str) -> Option<&'static [u8]> {
    ASSETS
        .iter()
        .find(|(p, _)| *p == path)
        .map(|(_, bytes)| *bytes)
}

/// GPUI's asset source: the icons, the logo and the fonts in assets/, and words turned to run down the page (vertical.rs).
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        if let Some(svg) = vertical::svg(path) {
            return Ok(Some(Cow::Owned(svg.into_bytes())));
        }
        Ok(asset(path).map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(ASSETS
            .iter()
            .filter(|(p, _)| p.starts_with(path))
            .map(|(p, _)| SharedString::from(*p))
            .collect())
    }
}

/// Loads the bundled fonts (theme::SANS and theme::MONO): the web has no system fonts, and natively the board should
/// look the same.
pub fn load_fonts(cx: &App) -> anyhow::Result<()> {
    let fonts = ASSETS
        .iter()
        .filter(|(p, _)| p.ends_with(".ttf"))
        .map(|(_, bytes)| Cow::Borrowed(*bytes))
        .collect();
    cx.text_system().add_fonts(fonts)
}

/// Opens the board's window (on the web, the page's canvas) showing `fixture` (`None`: loading, until
/// [`BoardView::set_fixture`]). `now_ms` fixes the time the relative
/// times count from, for comparing screenshots; `None` is the clock's.
pub fn open_board_window(
    cx: &mut App,
    fixture: Option<data::Fixture>,
    now_ms: Option<i64>,
) -> Entity<BoardView> {
    if let Err(e) = load_fonts(cx) {
        log::error!("failed to load the fonts: {e:#}");
    }
    let bounds = Bounds::centered(None, size(px(1600.), px(900.)), cx);
    let window = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(|_| BoardView::new(fixture, now_ms)),
        )
        .expect("failed to open the board's window");
    cx.activate(true);
    window
        .update(cx, |_, _, cx| cx.entity())
        .expect("the window was just opened")
}
