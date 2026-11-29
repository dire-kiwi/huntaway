//! The web UI's theme (apps/web/src/index.css's `@theme`, and the Tailwind colours its components use), as GPUI colours.

use gpui::{Hsla, Rgba, rgb, rgba};

use crate::data::Status;

pub fn bg() -> Rgba {
    rgb(0x0b0b0e)
}
pub fn panel() -> Rgba {
    rgb(0x111116)
}
pub fn panel_2() -> Rgba {
    rgb(0x16161d)
}
pub fn raised() -> Rgba {
    rgb(0x1c1c25)
}
pub fn line() -> Rgba {
    rgb(0x24242e)
}
pub fn fg() -> Rgba {
    rgb(0xe6e6ec)
}
pub fn muted() -> Rgba {
    rgb(0x9a9aab)
}
pub fn faint() -> Rgba {
    rgb(0x6b6b7b)
}
pub fn accent() -> Rgba {
    rgb(0x7c7cf8)
}
pub fn accent_strong() -> Rgba {
    rgb(0x6366f1)
}

/// `color` at `alpha` (Tailwind's `color/alpha`).
pub fn alpha(color: Rgba, alpha: f32) -> Hsla {
    let mut c: Hsla = color.into();
    c.a *= alpha;
    c
}

/// Tailwind's `white/[alpha]`.
pub fn white(a: f32) -> Hsla {
    alpha(rgb(0xffffff), a)
}

/// Tailwind's emerald-400 (the connected dot).
pub fn emerald_400() -> Rgba {
    rgb(0x00d492)
}
/// Tailwind's violet-300 (the sidebar's ready-to-check count).
pub fn violet_300() -> Rgba {
    rgb(0xc4b4ff)
}
/// Tailwind's amber-300 (the sidebar's needs-attention count).
pub fn amber_300() -> Rgba {
    rgb(0xffd230)
}
/// Tailwind's amber-200 (a card's attention reason).
pub fn amber_200() -> Rgba {
    rgb(0xfee685)
}
/// Text on a status bar's segments: black at 80%.
pub fn on_status() -> Rgba {
    rgba(0x000000cc)
}
/// Claude's mark, in its own orange.
pub fn claude() -> Rgba {
    rgb(0xd97757)
}

pub fn status(status: Status) -> Rgba {
    match status {
        Status::Todo => rgb(0x8b8b9c),
        Status::InProgress => rgb(0x60a5fa),
        Status::NeedsAttention => rgb(0xf59e0b),
        Status::InReview => rgb(0xa78bfa),
        Status::ReadyForMerge => rgb(0xf472b6),
        Status::Done => rgb(0x34d399),
        Status::Backlog => rgb(0x5f5f6e),
    }
}

/// The web UI's sans: its CSS asks for Inter, which it doesn't ship, so a browser draws the system's sans serif. This is
/// the one a Linux browser falls back to (fontconfig's sans-serif), bundled in assets/fonts so the board looks the same
/// on the web, where GPUI has no system fonts.
pub const SANS: &str = "Liberation Sans";
/// The web UI's mono: JetBrains Mono (its `@fontsource-variable/jetbrains-mono`), here the Nerd Font build of it, which
/// also has the symbols the web UI takes from "Symbols Nerd Font Mono".
pub const MONO: &str = "JetBrainsMono Nerd Font";
