//! The web UI's theme: apps/web/src/index.css's `@theme` colours, theme.ts's tint (HA-397), the Tailwind colours its
//! components use, and its fonts.
//!
//! The web UI has one appearance, dark (`color-scheme: dark`, `<html class="dark">`), and one theme setting: a
//! profile's tint, a colour whose hue the surfaces, lines, text and accent take on ([`Theme::tinted`]). The theme in
//! use is the current thread's ([`theme`], or the free functions [`bg`], [`panel`]…), set with [`set_theme`] or
//! [`set_tint`], which redraw every window: GPUI draws on one thread, and a view's helpers read it without a context.

use std::cell::Cell;

use gpui::{App, BoxShadow, Hsla, Rgba, point, px, rgb, rgba};

use crate::Status;

/// index.css's `@theme` colours that the tint changes, and the board's surfaces, lines and text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    /// `--color-bg`, the page.
    pub bg: Rgba,
    /// `--color-panel`: the sidebar, dialogs, menus, fields.
    pub panel: Rgba,
    /// `--color-panel-2`: cards, popovers.
    pub panel_2: Rgba,
    /// `--color-raised`: a secondary button, the active row.
    pub raised: Rgba,
    /// `--color-line`: borders and dividers.
    pub line: Rgba,
    /// `--color-line-strong`: a hovered border, a switch that's off.
    pub line_strong: Rgba,
    /// `--color-fg`: text.
    pub fg: Rgba,
    /// `--color-muted`: secondary text and icons.
    pub muted: Rgba,
    /// `--color-faint`: hints, placeholders, counts.
    pub faint: Rgba,
    /// `--color-accent`.
    pub accent: Rgba,
    /// `--color-accent-strong`: a primary button, a switch that's on.
    pub accent_strong: Rgba,
}

/// The stock theme's colours, as index.css (and theme.ts's `STOCK`) write them.
pub const STOCK: [(&str, u32); 11] = [
    ("bg", 0x0b0b0e),
    ("panel", 0x111116),
    ("panel-2", 0x16161d),
    ("raised", 0x1c1c25),
    ("line", 0x24242e),
    ("line-strong", 0x33333f),
    ("fg", 0xe6e6ec),
    ("muted", 0x9a9aab),
    ("faint", 0x6b6b7b),
    ("accent", 0x7c7cf8),
    ("accent-strong", 0x6366f1),
];

/// The picker's colour while no tint is set: the stock theme's accent (theme.ts's `DEFAULT_TINT`).
pub const DEFAULT_TINT: &str = "#7c7cf8";

/// How much more coloured than the stock theme's the surfaces get from a tint as strong as its accent.
const SURFACE_GAIN: f64 = 2.5;

impl Theme {
    /// index.css's colours.
    pub fn stock() -> Self {
        Self::from_hex(STOCK.map(|(_, hex)| hex))
    }

    fn from_hex(c: [u32; 11]) -> Self {
        Self {
            bg: rgb(c[0]),
            panel: rgb(c[1]),
            panel_2: rgb(c[2]),
            raised: rgb(c[3]),
            line: rgb(c[4]),
            line_strong: rgb(c[5]),
            fg: rgb(c[6]),
            muted: rgb(c[7]),
            faint: rgb(c[8]),
            accent: rgb(c[9]),
            accent_strong: rgb(c[10]),
        }
    }

    /// The theme for tint `hex` (`#rrggbb`), as theme.ts's `tintColors`: each colour keeps its own OKLCH lightness and
    /// takes the tint's hue; the accents take its chroma, the rest a multiple of the stock theme's slight colour.
    /// `None` for a string that isn't a colour.
    pub fn tinted(hex: &str) -> Option<Self> {
        Some(Self::from_hex(tint_colors(parse_hex(hex)?)))
    }

    /// Its colours by their names in index.css (`--color-<name>`), as `#rrggbb`.
    pub fn colors(&self) -> [(&'static str, String); 11] {
        let values = [
            self.bg,
            self.panel,
            self.panel_2,
            self.raised,
            self.line,
            self.line_strong,
            self.fg,
            self.muted,
            self.faint,
            self.accent,
            self.accent_strong,
        ];
        let b = |v: f32| (v * 255.).round() as u8;
        std::array::from_fn(|i| {
            let c = values[i];
            (
                STOCK[i].0,
                format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b)),
            )
        })
    }

    /// The stock theme for `None`, else [`Theme::tinted`] (the stock theme for a tint that isn't a colour, as the
    /// web UI shows one).
    pub fn for_tint(tint: Option<&str>) -> Self {
        tint.and_then(Self::tinted).unwrap_or_else(Self::stock)
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::stock()
    }
}

thread_local! {
    static CURRENT: Cell<Theme> = Cell::new(Theme::stock());
}

/// The theme in use.
pub fn theme() -> Theme {
    CURRENT.with(Cell::get)
}

/// Uses `theme` from now on, and redraws every window with it.
pub fn set_theme(theme: Theme, cx: &mut App) {
    if CURRENT.with(|c| c.replace(theme)) != theme {
        cx.refresh_windows();
    }
}

/// Shows tint `hex` (theme.ts's `applyTint`), or the stock theme for `None`.
pub fn set_tint(tint: Option<&str>, cx: &mut App) {
    set_theme(Theme::for_tint(tint), cx);
}

pub fn bg() -> Rgba {
    theme().bg
}
pub fn panel() -> Rgba {
    theme().panel
}
pub fn panel_2() -> Rgba {
    theme().panel_2
}
pub fn raised() -> Rgba {
    theme().raised
}
pub fn line() -> Rgba {
    theme().line
}
pub fn line_strong() -> Rgba {
    theme().line_strong
}
pub fn fg() -> Rgba {
    theme().fg
}
pub fn muted() -> Rgba {
    theme().muted
}
pub fn faint() -> Rgba {
    theme().faint
}
pub fn accent() -> Rgba {
    theme().accent
}
pub fn accent_strong() -> Rgba {
    theme().accent_strong
}

/// The status colours (`--color-st-*`), which a tint leaves as they are.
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

/// `color` at `alpha` (Tailwind's `color/alpha`).
pub fn alpha(color: impl Into<Hsla>, alpha: f32) -> Hsla {
    let mut c: Hsla = color.into();
    c.a *= alpha;
    c
}

/// Tailwind's `white/[alpha]`.
pub fn white(a: f32) -> Hsla {
    alpha(rgb(0xffffff), a)
}

/// Tailwind's `black/[alpha]`.
pub fn black(a: f32) -> Hsla {
    alpha(rgb(0x000000), a)
}

/// Text on a status bar's segments: black at 80%.
pub fn on_status() -> Rgba {
    rgba(0x000000cc)
}

/// Claude's mark, in its own orange.
pub fn claude() -> Rgba {
    rgb(0xd97757)
}

/// The `::selection` colour: the accent at 40%.
pub fn selection() -> Hsla {
    alpha(accent(), 0.4)
}

/// The scrollbar's thumb (`scrollbar-color: #2c2c38 transparent`).
pub fn scrollbar() -> Rgba {
    rgb(0x2c2c38)
}

/// `ring-<width> ring-<color>`: a solid line round the box, outside it.
pub fn ring(color: impl Into<Hsla>, width: f32) -> BoxShadow {
    BoxShadow {
        color: color.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(width),
        inset: false,
    }
}

fn shadow(color: Hsla, y: f32, blur: f32, spread: f32) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }
}

/// `shadow-xl shadow-black/<alpha>`: Tailwind's two layers, each in black at `alpha`.
pub fn shadow_xl(alpha: f32) -> Vec<BoxShadow> {
    vec![
        shadow(black(alpha), 20., 25., -5.),
        shadow(black(alpha), 8., 10., -6.),
    ]
}

/// `shadow-2xl shadow-black/<alpha>`.
pub fn shadow_2xl(alpha: f32) -> Vec<BoxShadow> {
    vec![shadow(black(alpha), 25., 50., -12.)]
}

/// Tailwind v4's colours that the web UI uses (theme.css's OKLCH, converted as Chromium does: clipped to sRGB).
pub mod tw {
    use gpui::Rgba;

    macro_rules! colors {
        ($($name:ident: $l:literal $c:literal $h:literal;)*) => {
            $(
                #[doc = concat!("`oklch(", stringify!($l), " ", stringify!($c), " ", stringify!($h), ")`")]
                pub fn $name() -> Rgba {
                    super::oklch_clipped($l, $c, $h)
                }
            )*
        };
    }

    colors! {
        red_200: 0.885 0.062 18.334;
        red_300: 0.808 0.114 19.571;
        red_400: 0.704 0.191 22.216;
        red_500: 0.637 0.237 25.331;
        amber_200: 0.924 0.12 95.746;
        amber_300: 0.879 0.169 91.605;
        amber_400: 0.828 0.189 84.429;
        amber_500: 0.769 0.188 70.08;
        green_400: 0.792 0.209 151.711;
        emerald_200: 0.905 0.093 164.15;
        emerald_300: 0.845 0.143 164.978;
        emerald_400: 0.765 0.177 163.223;
        emerald_500: 0.696 0.17 162.48;
        teal_400: 0.777 0.152 181.912;
        sky_300: 0.828 0.111 230.318;
        sky_400: 0.746 0.16 232.661;
        violet_300: 0.811 0.111 293.571;
        fuchsia_400: 0.74 0.238 322.16;
        zinc_400: 0.705 0.015 286.067;
    }
}

/// The web UI's sans: its CSS asks for Inter, which it doesn't ship, so a browser draws the system's sans serif. This is
/// the one a Linux browser falls back to (fontconfig's sans-serif), bundled in assets/fonts so the board looks the same
/// on the web, where GPUI has no system fonts. It has Regular and Bold only: CSS's 500 (`font-medium`) draws Regular
/// and 600 (`font-semibold`) Bold, as a browser does with a family of only those two.
pub const SANS: &str = "Liberation Sans";
/// The web UI's mono: JetBrains Mono (its `@fontsource-variable/jetbrains-mono`), here the Nerd Font build of it, which
/// also has the symbols the web UI takes from "Symbols Nerd Font Mono".
pub const MONO: &str = "JetBrainsMono Nerd Font";
/// The page's text size (`body { font-size: 14px }`), with Tailwind's line height of 1.5.
pub const TEXT_SIZE: f32 = 14.;

// sRGB and OKLCH (https://bottosson.github.io/posts/oklab/), as theme.ts has them.

#[derive(Clone, Copy, Debug, PartialEq)]
struct Lch {
    l: f64,
    c: f64,
    h: f64,
}

fn to_linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(v: f64) -> f64 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}

fn parse_hex(s: &str) -> Option<u32> {
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn hex_to_oklch(n: u32) -> Lch {
    let [r, g, b] = [n >> 16, (n >> 8) & 255, n & 255].map(|v| to_linear(f64::from(v) / 255.));
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
    let bb = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
    Lch {
        l: 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
        c: a.hypot(bb),
        h: (bb.atan2(a).to_degrees() + 360.) % 360.,
    }
}

/// Linear sRGB of `lch`, out of [0, 1] when it's outside sRGB.
fn oklch_to_linear(Lch { l: ll, c, h }: Lch) -> [f64; 3] {
    let a = c * h.to_radians().cos();
    let b = c * h.to_radians().sin();
    let l = (ll + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (ll - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (ll - 0.0894841775 * a - 1.291485548 * b).powi(3);
    [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
    ]
}

fn linear_to_hex(rgb: [f64; 3]) -> u32 {
    rgb.iter().fold(0, |n, v| {
        (n << 8) | (from_linear(*v).clamp(0., 1.) * 255.).round() as u32
    })
}

/// `lch` as a hex colour, with less chroma (same lightness and hue) where sRGB can't show it (theme.ts's `oklchToHex`).
fn oklch_to_hex(lch: Lch) -> u32 {
    let in_gamut = |c: f64| {
        oklch_to_linear(Lch { c, ..lch })
            .iter()
            .all(|v| (-1e-4..=1. + 1e-4).contains(v))
    };
    let mut c = lch.c;
    if !in_gamut(c) {
        let mut lo = 0.;
        for _ in 0..20 {
            let mid = (lo + c) / 2.;
            if in_gamut(mid) {
                lo = mid;
            } else {
                c = mid;
            }
        }
        c = lo;
    }
    linear_to_hex(oklch_to_linear(Lch { c, ..lch }))
}

/// A CSS `oklch(l c h)` as Chromium draws it: each channel clipped to sRGB.
pub fn oklch_clipped(l: f64, c: f64, h: f64) -> Rgba {
    rgb(linear_to_hex(oklch_to_linear(Lch { l, c, h })))
}

/// theme.ts's `tintColors`, in [`STOCK`]'s order.
fn tint_colors(tint: u32) -> [u32; 11] {
    let tint = hex_to_oklch(tint);
    let accent = hex_to_oklch(STOCK[9].1);
    let strength = (tint.c / accent.c).min(1.);
    STOCK.map(|(name, hex)| {
        let stock = hex_to_oklch(hex);
        let c = if name.starts_with("accent") {
            tint.c * (stock.c / accent.c)
        } else {
            stock.c * SURFACE_GAIN * strength
        };
        oklch_to_hex(Lch {
            l: stock.l,
            c,
            h: tint.h,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(c: Rgba) -> String {
        let n = |v: f32| (v * 255.).round() as u32;
        format!("#{:02x}{:02x}{:02x}", n(c.r), n(c.g), n(c.b))
    }

    // theme.ts's tintColors, run in Node on these tints.
    #[test]
    fn tints_as_the_web_ui() {
        let cases = [
            (
                "#7c7cf8",
                [
                    "#0a0b12", "#0f101d", "#141526", "#191a31", "#21223b", "#2f314f", "#e4e6f4",
                    "#9498c2", "#656991", "#7c7cf8", "#6a64f0",
                ],
            ),
            (
                "#e11d48",
                [
                    "#110909", "#1c0d0d", "#241011", "#2e1415", "#391b1d", "#4c292a", "#f4e2e2",
                    "#bf8d8e", "#8d5e5f", "#f83b5a", "#e50044",
                ],
            ),
            (
                "#10b981",
                [
                    "#070d0a", "#09150f", "#091b13", "#0b2218", "#122b20", "#1e3b2e", "#deeae3",
                    "#80a693", "#517664", "#00a874", "#009365",
                ],
            ),
            (
                "#F59E0B",
                [
                    "#0f0a05", "#181006", "#201406", "#291906", "#32210c", "#443017", "#efe5da",
                    "#b39676", "#826748", "#c37c00", "#ab6c00",
                ],
            ),
            (
                "#888888",
                [
                    "#0b0b0b", "#121212", "#171717", "#1d1d1d", "#252525", "#343434", "#e7e7e7",
                    "#9c9c9c", "#6d6d6d", "#8e8e8e", "#7c7c7c",
                ],
            ),
        ];
        for (tint, want) in cases {
            let t = Theme::tinted(tint).unwrap();
            let got = [
                t.bg,
                t.panel,
                t.panel_2,
                t.raised,
                t.line,
                t.line_strong,
                t.fg,
                t.muted,
                t.faint,
                t.accent,
                t.accent_strong,
            ]
            .map(hex);
            assert_eq!(got, want, "tint {tint}");
        }
    }

    #[test]
    fn not_a_colour_is_the_stock_theme() {
        assert_eq!(Theme::tinted("7c7cf8"), None);
        assert_eq!(Theme::tinted("#7c7cf"), None);
        assert_eq!(Theme::tinted("#7c7cfg"), None);
        assert_eq!(Theme::for_tint(Some("red")), Theme::stock());
        assert_eq!(Theme::for_tint(None), Theme::stock());
        assert_eq!(hex(Theme::stock().accent_strong), "#6366f1");
    }

    #[test]
    fn tailwind_colours_as_chromium_draws_them() {
        assert_eq!(hex(tw::emerald_400()), "#00d492");
        assert_eq!(hex(tw::violet_300()), "#c4b4ff");
        assert_eq!(hex(tw::amber_300()), "#ffd230");
        assert_eq!(hex(tw::amber_200()), "#fee685");
        assert_eq!(hex(tw::red_400()), "#ff6467");
    }
}
