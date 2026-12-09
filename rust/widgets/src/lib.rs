//! Huntaway's widgets in GPUI (HE-141, docs/plan/rust/02-ui.md): the web UI's theme (apps/web/src/index.css and
//! theme.ts), its fonts and icons as an asset source, and one GPUI component for each of the primitives of
//! apps/web/src/components/ui, drawn and behaving as the React ones do. Sizes are the web UI's CSS pixels.
//!
//! [`gallery::Gallery`] shows every primitive in its states, beside a React page of the same (apps/web/gallery.html),
//! for `scripts/ui-compare.mjs`.

use std::borrow::Cow;

use gpui::{App, AssetSource, KeyBinding, SharedString, Svg, Window, prelude::*, px, svg};
use serde::Deserialize;

mod icons;
pub mod theme;

pub mod agent;
pub mod break_all;
pub mod controls;
pub mod focus;
pub mod gallery;
pub mod help;
pub mod links;
pub mod list;
pub mod loading;
pub mod menu;
pub mod modal;
pub mod popover;
pub mod scroll;
pub mod select;
pub mod status;
pub mod text;
pub mod time;
pub mod tooltip;
pub mod window_controls;

pub use huntaway_a11y as a11y;
pub use icons::Icon;
pub use theme::{Theme, set_theme, set_tint, theme};

/// Everything in assets/ (fonts, icons, the logo), embedded by build.rs: `(path, bytes)`.
static ASSETS: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/assets.rs"));

/// The bytes of an asset, by its path in assets/ (`icons/check.svg`, `fonts/LiberationSans-Regular.ttf`).
pub fn asset(path: &str) -> Option<&'static [u8]> {
    ASSETS
        .iter()
        .find(|(p, _)| *p == path)
        .map(|(_, bytes)| *bytes)
}

/// GPUI's asset source for the icons, the marks, the logo and the fonts. A crate with assets of its own (huntaway-ui's
/// words written down the page) wraps it.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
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

/// Loads the bundled fonts ([`theme::SANS`] and [`theme::MONO`]): the web has no system fonts, and natively the board
/// should look the same.
pub fn load_fonts(cx: &App) -> anyhow::Result<()> {
    let fonts = ASSETS
        .iter()
        .filter(|(p, _)| p.ends_with(".ttf"))
        .map(|(_, bytes)| Cow::Borrowed(*bytes))
        .collect();
    cx.text_system().add_fonts(fonts)
}

/// Sets up the widgets: the fonts and the keys the primitives bind (Tab round a dialog, a menu's and a list's arrows).
pub fn init(cx: &mut App) {
    MAC.with(|m| {
        m.set(matches!(
            cx.platform_info().os,
            gpui::OperatingSystem::Mac | gpui::OperatingSystem::Ios
        ))
    });
    if let Err(e) = load_fonts(cx) {
        log::error!("failed to load the fonts: {e:#}");
    }
    cx.bind_keys([
        KeyBinding::new("tab", focus::FocusNext, None),
        KeyBinding::new("shift-tab", focus::FocusPrev, None),
    ]);
}

/// An icon at `size` px in `color` (lucide's are drawn in `currentColor`: pass the text's colour).
pub fn icon(icon: Icon, size: f32, color: impl Into<gpui::Hsla>) -> Svg {
    asset_icon(icon.path(), size, color)
}

/// An SVG of the asset source at `size` px in `color` (the marks, the status icons).
pub fn asset_icon(path: impl Into<SharedString>, size: f32, color: impl Into<gpui::Hsla>) -> Svg {
    svg()
        .path(path.into())
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// Whether the window is in the web UI's narrow layout (narrow.ts's `NARROW_QUERY`: under 700 px wide).
pub fn narrow(window: &Window) -> bool {
    window.viewport_size().width < px(700.)
}

thread_local! {
    static TOUCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the main pointer is a touch screen (narrow.ts's `TOUCH_QUERY`, `pointer: coarse`): the page says so as it
/// starts (rust/web).
pub fn touch() -> bool {
    TOUCH.with(std::cell::Cell::get)
}

pub fn set_touch(touch: bool) {
    TOUCH.with(|t| t.set(touch));
}

thread_local! {
    static MAC: std::cell::Cell<bool> = const { std::cell::Cell::new(cfg!(target_os = "macos")) };
}

/// Whether the user's machine is a Mac (or an iPhone or iPad), whose shortcuts are on ⌘: in a browser, the machine it
/// runs on, which the wasm build's `cfg!(target_os)` doesn't know (`IS_MAC`). Set by [`init`].
pub fn mac() -> bool {
    MAC.with(std::cell::Cell::get)
}

thread_local! {
    static REDUCED_MOTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether motion is reduced (`prefers-reduced-motion`): the spinner and the running dot stand still.
pub fn reduced_motion() -> bool {
    REDUCED_MOTION.with(std::cell::Cell::get)
}

pub fn set_reduced_motion(reduced: bool) {
    REDUCED_MOTION.with(|c| c.set(reduced));
}

/// A task's column (`Status` in the contract).
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Backlog,
    Todo,
    InProgress,
    NeedsAttention,
    InReview,
    ReadyForMerge,
    Done,
}

impl Status {
    /// The board's columns, in order (Ready for merge is a label in the header instead).
    pub const COLUMNS: [Status; 6] = [
        Status::Backlog,
        Status::Todo,
        Status::InProgress,
        Status::NeedsAttention,
        Status::InReview,
        Status::Done,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Status::Backlog => "Backlog",
            Status::Todo => "To do",
            Status::InProgress => "In progress",
            Status::NeedsAttention => "Needs attention",
            Status::InReview => "In review",
            Status::ReadyForMerge => "Ready for merge",
            Status::Done => "Done",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Status::Backlog => "backlog",
            Status::Todo => "todo",
            Status::InProgress => "in_progress",
            Status::NeedsAttention => "needs_attention",
            Status::InReview => "in_review",
            Status::ReadyForMerge => "ready_for_merge",
            Status::Done => "done",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_an_asset() {
        for icon in Icon::ALL {
            assert!(asset(icon.path()).is_some(), "{icon:?}: {}", icon.path());
        }
        for status in Status::COLUMNS {
            for size in 11..=14 {
                assert!(asset(&status::icon_path(status, size)).is_some());
            }
        }
        for mark in [
            "agent-claude",
            "agent-codex",
            "agent-acp",
            "github",
            "asana",
        ] {
            assert!(asset(&format!("icons/{mark}.svg")).is_some(), "{mark}");
        }
    }
}
