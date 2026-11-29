//! The terminal's colours: the React terminal's xterm.js theme (Terminal.tsx's `THEME`), xterm's 256, and how a cell's
//! colours are worked out as xterm.js's DOM renderer does (DomRendererRowFactory.ts): inverse, bold in the bright
//! colours, dim at half opacity, and `minimumContrastRatio: 4.5` (Color.ts's `ensureContrastRatio`).

use vte::ansi::Rgb;

use crate::term::{Paint, Pen, flags};

/// An sRGB colour with its alpha (0-255).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn hex(v: u32) -> Self {
        Self {
            r: (v >> 16) as u8,
            g: (v >> 8) as u8,
            b: v as u8,
            a: 255,
        }
    }

    const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// `color.multiplyOpacity`.
    pub fn with_opacity(self, f: f32) -> Self {
        Self {
            a: (self.a as f32 * f).round() as u8,
            ..self
        }
    }

    fn luminance(self) -> f64 {
        luminance(self.r, self.g, self.b)
    }
}

pub const BACKGROUND: Rgba = Rgba::hex(0x0b0b0e);
pub const FOREGROUND: Rgba = Rgba::hex(0xe6e6ec);
pub const CURSOR: Rgba = Rgba::hex(0xc4c4f8);
pub const CURSOR_ACCENT: Rgba = Rgba::hex(0x0b0b0e);
/// `selectionBackground: "#7c7cf866"`.
pub const SELECTION: Rgba = Rgba {
    r: 0x7c,
    g: 0x7c,
    b: 0xf8,
    a: 0x66,
};
pub const MINIMUM_CONTRAST: f64 = 4.5;

/// black, red, green, yellow, blue, magenta, cyan, white, then their bright ones.
pub const ANSI: [Rgba; 16] = [
    Rgba::hex(0x1c1c25),
    Rgba::hex(0xf87171),
    Rgba::hex(0x4ade80),
    Rgba::hex(0xfacc15),
    Rgba::hex(0x60a5fa),
    Rgba::hex(0xc084fc),
    Rgba::hex(0x22d3ee),
    Rgba::hex(0xd4d4dc),
    Rgba::hex(0x6b6b7b),
    Rgba::hex(0xfca5a5),
    Rgba::hex(0x86efac),
    Rgba::hex(0xfde68a),
    Rgba::hex(0x93c5fd),
    Rgba::hex(0xd8b4fe),
    Rgba::hex(0x67e8f9),
    Rgba::hex(0xf4f4f8),
];

/// xterm's colour `i` of 256 with the theme's first 16.
pub fn indexed(i: u8) -> Rgba {
    match i {
        0..=15 => ANSI[i as usize],
        16..=231 => {
            let v = [0x00, 0x5f, 0x87, 0xaf, 0xd7, 0xff];
            let i = i - 16;
            Rgba::rgb(
                v[(i / 36) as usize],
                v[(i / 6 % 6) as usize],
                v[(i % 6) as usize],
            )
        }
        _ => {
            let g = 8 + (i - 232) * 10;
            Rgba::rgb(g, g, g)
        }
    }
}

/// The colours a program changed (OSC 4, 10, 11, 12), over the theme's.
#[derive(Debug, Clone, Default)]
pub struct Palette {
    set: std::collections::HashMap<usize, Rgb>,
}

impl Palette {
    pub fn set(&mut self, index: usize, color: Option<Rgb>) {
        match color {
            Some(c) => {
                self.set.insert(index, c);
            }
            None => {
                self.set.remove(&index);
            }
        }
    }

    /// Colour `index`: 0-255, then the foreground (256), background and cursor.
    pub fn get(&self, index: usize) -> Option<Rgb> {
        if let Some(c) = self.set.get(&index) {
            return Some(*c);
        }
        let c = match index {
            0..=255 => indexed(index as u8),
            256 => FOREGROUND,
            257 => BACKGROUND,
            258 => CURSOR,
            _ => return None,
        };
        Some(Rgb {
            r: c.r,
            g: c.g,
            b: c.b,
        })
    }

    fn rgba(&self, index: usize) -> Rgba {
        self.get(index)
            .map_or(FOREGROUND, |c| Rgba::rgb(c.r, c.g, c.b))
    }

    pub fn background(&self) -> Rgba {
        self.rgba(257)
    }

    pub fn foreground(&self) -> Rgba {
        self.rgba(256)
    }

    /// A cell's text and background colours (None for the background: the terminal's own), `selected` as the DOM
    /// renderer works them out.
    pub fn cell(&self, pen: &Pen, selected: bool) -> (Rgba, Option<Rgba>) {
        let (mut fg, mut bg) = (pen.fg, pen.bg);
        let inverse = pen.has(flags::INVERSE);
        if inverse {
            std::mem::swap(&mut fg, &mut bg);
        }
        let mut bg_override = None;
        let resolved_bg = match bg {
            Paint::Indexed(i) => self.rgba(i as usize),
            Paint::Rgb(r, g, b) => Rgba::rgb(r, g, b),
            Paint::Default if inverse => self.foreground(),
            Paint::Default => self.background(),
        };
        let drawn_bg = match bg {
            Paint::Default if !inverse => None,
            _ => Some(resolved_bg),
        };
        if selected {
            bg_override = Some(blend(self.background(), SELECTION));
        } else if pen.has(flags::DIM) {
            bg_override = Some(resolved_bg.with_opacity(0.5));
        }
        // The default text colour is checked as the foreground even when inverse (as xterm.js does), so inverse text
        // on the default colours comes out a grey that reads on the foreground.
        let (color, unadjusted) = match fg {
            Paint::Indexed(mut i) => {
                if pen.has(flags::BOLD) && i < 8 {
                    i += 8;
                }
                let c = self.rgba(i as usize);
                (c, c)
            }
            Paint::Rgb(r, g, b) => (Rgba::rgb(r, g, b), Rgba::rgb(r, g, b)),
            Paint::Default if inverse => (self.foreground(), self.background()),
            Paint::Default => (self.foreground(), self.foreground()),
        };
        let ratio = MINIMUM_CONTRAST / if pen.has(flags::DIM) { 2. } else { 1. };
        let against = bg_override.unwrap_or(resolved_bg);
        let color = match ensure_contrast(against, color, ratio) {
            Some(adjusted) => adjusted,
            None if pen.has(flags::DIM) => unadjusted.with_opacity(0.5),
            None => unadjusted,
        };
        (color, drawn_bg)
    }
}

/// `rgba.blend`: `fg` over an opaque `bg`.
pub fn blend(bg: Rgba, fg: Rgba) -> Rgba {
    let a = fg.a as f64 / 255.;
    let mix = |b: u8, f: u8| (b as f64 + (f as f64 - b as f64) * a).round() as u8;
    Rgba::rgb(mix(bg.r, fg.r), mix(bg.g, fg.g), mix(bg.b, fg.b))
}

fn luminance(r: u8, g: u8, b: u8) -> f64 {
    let c = |v: u8| {
        let s = v as f64 / 255.;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    c(r) * 0.2126 + c(g) * 0.7152 + c(b) * 0.0722
}

fn contrast(l1: f64, l2: f64) -> f64 {
    if l1 < l2 {
        (l2 + 0.05) / (l1 + 0.05)
    } else {
        (l1 + 0.05) / (l2 + 0.05)
    }
}

fn reduce(bg: Rgba, fg: Rgba, ratio: f64) -> Rgba {
    let bl = bg.luminance();
    let (mut r, mut g, mut b) = (fg.r as i32, fg.g as i32, fg.b as i32);
    let mut cr = contrast(luminance(r as u8, g as u8, b as u8), bl);
    while cr < ratio && (r > 0 || g > 0 || b > 0) {
        r -= (r as f64 * 0.1).ceil().max(0.) as i32;
        g -= (g as f64 * 0.1).ceil().max(0.) as i32;
        b -= (b as f64 * 0.1).ceil().max(0.) as i32;
        cr = contrast(luminance(r as u8, g as u8, b as u8), bl);
    }
    Rgba::rgb(r as u8, g as u8, b as u8)
}

fn increase(bg: Rgba, fg: Rgba, ratio: f64) -> Rgba {
    let bl = bg.luminance();
    let (mut r, mut g, mut b) = (fg.r as i32, fg.g as i32, fg.b as i32);
    let mut cr = contrast(luminance(r as u8, g as u8, b as u8), bl);
    while cr < ratio && (r < 255 || g < 255 || b < 255) {
        r = (r + ((255 - r) as f64 * 0.1).ceil() as i32).min(255);
        g = (g + ((255 - g) as f64 * 0.1).ceil() as i32).min(255);
        b = (b + ((255 - b) as f64 * 0.1).ceil() as i32).min(255);
        cr = contrast(luminance(r as u8, g as u8, b as u8), bl);
    }
    Rgba::rgb(r as u8, g as u8, b as u8)
}

/// `ensureContrastRatio`: `fg` lightened or darkened until it is `ratio` from `bg`; None when it already is.
pub fn ensure_contrast(bg: Rgba, fg: Rgba, ratio: f64) -> Option<Rgba> {
    let (bl, fl) = (bg.luminance(), fg.luminance());
    if contrast(bl, fl) >= ratio {
        return None;
    }
    let ratio_of = |c: Rgba| contrast(bl, c.luminance());
    type Shift = fn(Rgba, Rgba, f64) -> Rgba;
    let (first, second): (Shift, Shift) = if fl < bl {
        (reduce, increase)
    } else {
        (increase, reduce)
    };
    let a = first(bg, fg, ratio);
    if ratio_of(a) >= ratio {
        return Some(a);
    }
    let b = second(bg, fg, ratio);
    Some(if ratio_of(a) > ratio_of(b) { a } else { b })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_256_colours() {
        assert_eq!(indexed(1), Rgba::hex(0xf87171));
        assert_eq!(indexed(16), Rgba::hex(0x000000));
        assert_eq!(indexed(196), Rgba::hex(0xff0000));
        assert_eq!(indexed(231), Rgba::hex(0xffffff));
        assert_eq!(indexed(232), Rgba::hex(0x080808));
        assert_eq!(indexed(255), Rgba::hex(0xeeeeee));
    }

    #[test]
    fn dark_text_is_lightened_to_be_read() {
        // The theme's black and bright black on its background are lifted; its red already reads.
        let black = ensure_contrast(BACKGROUND, ANSI[0], MINIMUM_CONTRAST).unwrap();
        assert!(black.r > ANSI[0].r);
        assert!(ensure_contrast(BACKGROUND, ANSI[8], MINIMUM_CONTRAST).is_some());
        assert_eq!(ensure_contrast(BACKGROUND, ANSI[1], MINIMUM_CONTRAST), None);
    }

    #[test]
    fn a_cells_colours() {
        let p = Palette::default();
        let pen = Pen {
            fg: Paint::Indexed(4),
            bg: Paint::Default,
            flags: flags::BOLD,
        };
        // Bold blue is drawn bright blue, on the terminal's own background.
        assert_eq!(p.cell(&pen, false), (ANSI[12], None));
        let inverse = Pen {
            flags: flags::INVERSE,
            ..Pen::default()
        };
        let (text, bg) = p.cell(&inverse, false);
        assert_eq!(bg, Some(FOREGROUND));
        // A grey, not the background: the foreground made to read on itself.
        assert!(text.r > BACKGROUND.r + 40 && text.r < FOREGROUND.r - 40);
    }
}
