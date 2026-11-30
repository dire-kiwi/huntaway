//! Tailwind's type scale and weights as the web UI uses them. GPUI's own `text_xs()`… set only the size; Tailwind's
//! also set the line height. A size in brackets (`text-[13px]`) sets only the size, and the line height is the page's
//! 1.5 times it, inherited as a factor (set once at the root with [`page`]).

use gpui::{
    Div, Font, FontWeight, Hsla, ParentElement, Pixels, SharedString, Styled, StyledText, TextRun,
    Window, div, font, px, relative,
};

use crate::theme;

pub trait TextStyles: Styled + Sized {
    /// `text-[<size>px]`: the size, with the line height it inherits.
    fn text_px(self, size: f32) -> Self {
        self.text_size(px(size))
    }

    /// `text-xs`: 12px on 16px.
    fn text_tw_xs(self) -> Self {
        self.text_size(px(12.)).line_height(px(16.))
    }

    /// `text-sm`: 14px on 20px.
    fn text_tw_sm(self) -> Self {
        self.text_size(px(14.)).line_height(px(20.))
    }

    /// `text-base`: 16px on 24px.
    fn text_tw_base(self) -> Self {
        self.text_size(px(16.)).line_height(px(24.))
    }

    /// `text-lg`: 18px on 28px.
    fn text_tw_lg(self) -> Self {
        self.text_size(px(18.)).line_height(px(28.))
    }

    /// `leading-<factor>` (`leading-relaxed` is 1.625, `leading-snug` 1.375, `leading-none` 1).
    fn leading(self, factor: f32) -> Self {
        self.line_height(line(factor))
    }

    /// `font-medium` (500), which the bundled sans (Regular and Bold) draws in Regular, as a browser does.
    fn medium(self) -> Self {
        self.font_weight(FontWeight::NORMAL)
    }

    /// `font-semibold` (600), which the bundled sans draws in Bold.
    fn semibold(self) -> Self {
        self.font_weight(FontWeight::BOLD)
    }

    /// `font-mono`.
    fn mono(self) -> Self {
        self.font_family(theme::MONO)
    }
}

impl<T: Styled> TextStyles for T {}

/// A paragraph of text with `<code>` in it: `parts` are `(is_code, text)`, the text in the sans in `color`, the code in
/// the mono (at the same size, as Tailwind's `code { font-size: 1em }`) in `code_color`. It wraps as one paragraph.
pub fn with_code(
    parts: &[(bool, &str)],
    color: impl Into<Hsla>,
    code_color: impl Into<Hsla>,
) -> StyledText {
    let (color, code_color) = (color.into(), code_color.into());
    let text: String = parts.iter().map(|(_, t)| *t).collect();
    let runs = parts
        .iter()
        .map(|(is_code, t)| TextRun {
            len: t.len(),
            font: font(if *is_code { theme::MONO } else { theme::SANS }),
            color: if *is_code { code_color } else { color },
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect();
    StyledText::new(text).with_runs(runs)
}

/// A line height of `factor` times the text's size. GPUI rounds it to a whole pixel, a half towards zero (13px on 1.5
/// is 19px), and puts the baseline in the middle of that; Chromium keeps the half (19.5) and rounds the baseline. A
/// line starting on a whole pixel has its baseline where Chromium's is, which is most of them; a stack of lines drifts
/// up half a pixel a line. Where a one-line block in a column moves what's under it (a heading), give it Chromium's
/// height rounded a half up ([`line_box`]).
pub fn line(factor: f32) -> gpui::DefiniteLength {
    relative(factor)
}

/// The height Chromium's line of `size` px on `factor` takes on screen: its fractional height, a half rounded up.
pub fn line_box(size: f32, factor: f32) -> Pixels {
    px((size * factor + 0.001).round())
}

/// Where the baseline of a line of the bundled sans at `size` px on `factor` falls, from the line's top: in Chromium,
/// which rounds the font's ascent and descent and keeps the line's fractional height; and in GPUI, which keeps the
/// metrics and rounds the height a half towards zero (Liberation Sans: ascent 0.905, descent 0.212 of the size).
fn baselines(size: f32, factor: f32) -> (f32, f32) {
    let (ascent, descent) = (0.905 * size, 0.212 * size);
    let chromium = (size * factor - (ascent.round() + descent.round())) / 2. + ascent.round();
    let gpui_line = (size * factor - 0.5).ceil();
    let gpui = (gpui_line - ascent - descent) / 2. + ascent;
    (chromium, gpui)
}

/// The rows of a list as Chromium draws them: `count` rows of `height` (fractional: 31.5 for `py-1.5` around a line
/// of 19.5) starting `offset` below a whole pixel, each with a line of `size` px on `factor` at `pad` below its top.
/// GPUI lays out whole pixels, so each row gets the height between its snapped edges (31, 32, 31…) and the padding
/// that puts its baseline on Chromium's pixel: `(height, padding top)` for each.
pub fn chromium_rows(
    count: usize,
    offset: f32,
    height: f32,
    pad: f32,
    size: f32,
    factor: f32,
) -> Vec<(f32, f32)> {
    let (chromium, gpui) = baselines(size, factor);
    // Chromium snaps a box's edge to the nearest pixel, a half up, and a glyph's baseline too.
    let snap = |y: f32| (y + 0.001).round();
    (0..count)
        .map(|k| {
            let top = offset + height * k as f32;
            let (t, b) = (snap(top), snap(top + height));
            let baseline = snap(top + pad + chromium);
            // GPUI's baseline is the text's top plus `gpui`, rounded a half towards zero.
            let text_top = (baseline - gpui - t + 0.49).floor();
            (b - t, text_top)
        })
        .collect()
}

/// How wide `text` is on one line in `family` at `size` and `weight`, unrounded.
pub fn text_width(
    window: &Window,
    text: &str,
    family: &'static str,
    size: f32,
    weight: FontWeight,
) -> Pixels {
    let run = TextRun {
        len: text.len(),
        font: Font {
            weight,
            ..font(family)
        },
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(SharedString::from(text.to_string()), px(size), &[run], None)
        .width
}

/// `text` on one line in a box as wide as Chromium makes it. GPUI rounds a text's measured width up to a whole pixel,
/// where Chromium keeps the fraction, so a row of labels (buttons, keys) drifts a pixel right per label; a box of the
/// text's own width, which GPUI rounds to the nearest pixel, doesn't. The text's style is the caller's to give again:
/// `family`, `size` and `weight` must be what it's drawn in.
pub fn sized_text(
    window: &Window,
    text: impl Into<SharedString>,
    family: &'static str,
    size: f32,
    weight: FontWeight,
) -> Div {
    let text = text.into();
    let w = text_width(window, &text, family, size, weight);
    div()
        .flex_none()
        .w(w + px(0.001))
        .whitespace_nowrap()
        .child(crate::a11y::text(text))
}

/// The page's text, as index.css's `body` sets it: the sans at 14px on 1.5, in the theme's text colour.
pub fn page<T: Styled>(el: T) -> T {
    el.font_family(theme::SANS)
        .text_size(px(theme::TEXT_SIZE))
        .line_height(line(1.5))
        .text_color(theme::fg())
}
