//! `huntaway-desktop` (HE-141, G6.2; docs/plan/rust/02-ui.md, The desktop app): Huntaway's desktop app in GPUI, in
//! place of apps/desktop's Electron shell. It finds or starts the board's server as the Electron app does (a server on
//! the port, else the launcher, which runs `huntaway-rs`), shows the progress page while the server starts (its
//! `HUNTAWAY_PROGRESS` lines) and the error page when it can't, and then huntaway-ui's board in its windows, over
//! huntaway-client's native websocket (plain or TLS).
//!
//! - [`config`]: desktop.json, the port, the data folder, the server to start.
//! - [`progress`]: what the server's lines for the app say, as the pages show it.
//! - [`health`]: whether a server answers on the port.
//! - [`servers`]: finding, starting, restarting and stopping the server.
//! - [`pages`]: the progress and error pages.
//! - [`app`]: the windows.
//! - [`forwards`]: a task's dev server forwarded here with tailcat.
//! - [`title_bar`]: what stands in for the windows' title bars, which they don't have.
//! - [`single`]: one app per folder; starting it again opens a window in the one that runs.
//! - [`update`]: updating the app's own package from a release, and starting the new one.

pub mod app;
pub mod config;
pub mod forwards;
pub mod health;
pub mod pages;
pub mod progress;
pub mod servers;
pub mod single;
pub mod title_bar;
pub mod update;

/// The assets the views load: huntaway-markdown's (its fonts, its icons under `markdown/`), then huntaway-ui's.
pub struct Assets;

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        match huntaway_markdown::asset(path) {
            Some(bytes) => Ok(Some(bytes)),
            None => huntaway_ui::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<gpui::SharedString>> {
        huntaway_ui::Assets.list(path)
    }
}

/// Sets up what the views need: the widgets, the inputs' keys, the fonts (the bundled ones, as on the web).
pub fn init(cx: &mut gpui::App) {
    huntaway_ui::init(cx);
    if let Err(e) = huntaway_ui::load_fonts(cx).and_then(|()| huntaway_markdown::load_fonts(cx)) {
        eprintln!("failed to load the fonts: {e:#}");
    }
    huntaway_markdown::init(cx);
}
