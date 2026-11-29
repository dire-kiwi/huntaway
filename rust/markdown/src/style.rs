//! The look: `.prose-chat` (apps/web/src/index.css: Tailwind Typography's `prose prose-invert prose-sm` with the board's
//! colours) and HighlightedCode's classes, in CSS pixels at the 14px body size.

use gpui::{Hsla, Rgba, rgb};

/// The bundled sans (the web asks for Inter, which it doesn't ship; Chromium falls back to this) and mono.
pub const SANS: &str = "Liberation Sans";
pub const MONO: &str = "JetBrainsMono Nerd Font";

pub fn hex(c: u32) -> Hsla {
    rgb(c).into()
}

fn with_alpha(c: Rgba, a: f32) -> Hsla {
    let mut h: Hsla = c.into();
    h.a *= a;
    h
}

/// `--tw-prose-body`: the board's text colour.
pub fn body() -> Hsla {
    hex(0xe6e6ec)
}
pub fn headings() -> Hsla {
    hex(0xf4f4f8)
}
/// `--tw-prose-invert-bold`.
pub fn bold() -> Hsla {
    hex(0xffffff)
}
pub fn links() -> Hsla {
    hex(0x7c7cf8)
}
pub fn code() -> Hsla {
    hex(0xe9e3ff)
}
/// Inline code's background: `bg-white/[0.06]`.
pub fn code_bg() -> Hsla {
    with_alpha(rgb(0xffffff), 0.06)
}
pub fn pre_bg() -> Hsla {
    hex(0x0e0e13)
}
pub fn pre_code() -> Hsla {
    hex(0xdcdce6)
}
/// Bullets and numbers: the board's faint text.
pub fn markers() -> Hsla {
    hex(0x6b6b7b)
}
/// `--color-line`: rules, table rows, code blocks' borders.
pub fn line() -> Hsla {
    hex(0x24242e)
}
/// `--color-line-strong`: quotes' and table heads' borders.
pub fn line_strong() -> Hsla {
    hex(0x33333f)
}
/// `--tw-prose-invert-quotes`: Tailwind's gray-100.
pub fn quotes() -> Hsla {
    hex(0xf3f4f6)
}
/// HighlightedCode's background (`bg-[#0b0b0e]`).
pub fn code_block_bg() -> Hsla {
    hex(0x0b0b0e)
}
/// Selected text's background: the accent at 40%.
pub fn selection() -> Hsla {
    with_alpha(rgb(0x7c7cf8), 0.4)
}

/// The body: 14px, a line height of 1.6.
pub const BODY: f32 = 14.;
/// `1.6 * 14` as Chromium has it: in doubles, then a float (22.3999996px).
pub const BODY_LH: f32 = (1.6_f64 * 14.) as f32;

/// Tailwind Typography's `em(px, base)` at a font size of `size`, as Chromium computes it: the plugin's ratio rounded to
/// seven decimals (16/14 is 1.1428571em), times the size in doubles, kept as a float (15.9999990px), which block.rs's
/// `lu` then keeps in 64ths of a pixel (15.984375px). Over a long document the difference is pixels.
pub fn em(px: f32, base: f32, size: f32) -> f32 {
    let ratio = (f64::from(px) / f64::from(base) * 1e7).round() / 1e7;
    (ratio * f64::from(size)) as f32
}
