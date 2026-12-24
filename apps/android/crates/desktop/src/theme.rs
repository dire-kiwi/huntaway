//! Colours and text styles. The dark ones are the web board's (the `--color-*` variables of apps/web/src/styles.css),
//! which has no light ones: those are this app's own.

use std::cell::Cell;

use huntaway_client::logic::tint::tinted;
use huntaway_client::model::Status;
use rune::Color;

/// The colours that a profile's tint gives its hue, dark and light: those of [`Base`], in its order.
const BASE: [(u32, u32); 11] = [
    (0x0b0b0e, 0xf6f6f9),
    (0x111116, 0xfbfbfd),
    (0x16161d, 0xffffff),
    (0x1c1c25, 0xececf2),
    (0x24242e, 0xdfdfe7),
    (0x33333f, 0xc6c6d3),
    (0xe6e6ec, 0x1c1c24),
    (0x9a9aab, 0x595969),
    (0x6b6b7b, 0x7b7b8c),
    (0x7c7cf8, 0x5552e0),
    (0x6366f1, 0x5b5ef0),
];

#[derive(Clone, Copy)]
enum Base {
    Bg,
    Panel,
    Panel2,
    Raised,
    Line,
    LineStrong,
    Fg,
    Muted,
    Faint,
    Accent,
    AccentStrong,
}

/// What everything is drawn in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Look {
    pub dark: bool,
    pub tint: Option<u32>,
}

thread_local! {
    static LOOK: Cell<Look> = const { Cell::new(Look { dark: true, tint: None }) };
    /// The colours of [`BASE`] in the last tint, for dark and for light.
    static TINTED: Cell<(Option<u32>, [[u32; 11]; 2])> = const { Cell::new((None, [[0; 11]; 2])) };
}

/// Says which colours everything drawn from now on has. The view calls it first.
pub fn set(look: Look) {
    LOOK.set(look);
    let Some(tint) = look.tint.filter(|_| TINTED.get().0 != look.tint) else { return };
    let of = |dark: bool| {
        let one = |(d, l): (u32, u32)| if dark { d } else { l };
        let accent = one(BASE[Base::Accent as usize]);
        std::array::from_fn(|i| tinted(one(BASE[i]), accent, tint, i >= Base::Accent as usize))
    };
    TINTED.set((look.tint, [of(false), of(true)]));
}

/// What is drawn now, to tell what was drawn before from.
pub fn look() -> Look {
    LOOK.get()
}

pub fn dark() -> bool {
    look().dark
}

fn base(of: Base) -> Color {
    let Look { dark, tint } = look();
    let (d, l) = BASE[of as usize];
    Color::srgb(match tint {
        Some(_) => TINTED.get().1[usize::from(dark)][of as usize],
        None if dark => d,
        None => l,
    })
}

macro_rules! bases {
    ($($name:ident = $of:ident;)*) => {
        $(pub fn $name() -> Color { base(Base::$of) })*
    };
}

bases! {
    bg = Bg;
    panel = Panel;
    panel2 = Panel2;
    raised = Raised;
    line = Line;
    line_strong = LineStrong;
    fg = Fg;
    muted = Muted;
    faint = Faint;
    accent = Accent;
    accent_strong = AccentStrong;
}

macro_rules! colors {
    ($($(#[$doc:meta])* $name:ident = $dark:literal, $light:literal;)*) => {
        $($(#[$doc])* pub fn $name() -> Color { Color::srgb(if dark() { $dark } else { $light }) })*
    };
}

colors! {
    /// Headings of what an agent writes.
    heading = 0xf4f4f8, 0x101016;
    red = 0xf87171, 0xc81e1e;
    amber = 0xfbbf24, 0xb45309;
    /// The words of what needs a person, on amber.
    amber_ink = 0xfde68a, 0x854d0e;
    green = 0x34d399, 0x047857;
    sky = 0x7dd3fc, 0x0369a1;
    teal = 0x2dd4bf, 0x0f766e;
    pink = 0xe879f9, 0xa21caf;
    code_bg = 0x0c0c10, 0xf1f1f5;
    code = 0xc9c9d6, 0x33333f;
    pre_bg = 0x0e0e13, 0xf1f1f5;
    pre = 0xdcdce6, 0x2a2a35;
    inline_code = 0xe9e3ff, 0x4c1d95;
    /// What a tool was run on.
    tool = 0xb9b9c8, 0x47475a;
}

/// What a column of the board is filled with: the web's `bg-panel/50` on the page, which an unread card shows through.
pub fn column() -> Color {
    tint(bg(), panel(), 0.5)
}

/// `over` at `alpha` on `under`, blended as a browser does: in sRGB, where [`Color::mix`] goes through linear light and
/// comes out far stronger on a dark ground.
pub fn tint(under: Color, over: Color, alpha: f32) -> Color {
    let encode = |c: f32| if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    let one = |a: f32, b: f32| ((encode(a) * (1.0 - alpha) + encode(b) * alpha) * 255.0).round() as u8;
    Color::srgb_u8(one(under.r, over.r), one(under.g, over.g), one(under.b, over.b))
}

/// Under the pointer.
pub fn hover() -> Color {
    if dark() { Color::WHITE.alpha(0.05) } else { Color::BLACK.alpha(0.045) }
}

/// What a dialog stands on.
pub fn scrim() -> Color {
    Color::BLACK.alpha(if dark() { 0.6 } else { 0.35 })
}

pub fn status(status: Status) -> Color {
    let (dark_ink, light_ink) = match status {
        Status::Backlog => (0x5f5f6e, 0x8b8b9c),
        Status::Todo => (0x8b8b9c, 0x6b6b7b),
        Status::InProgress => (0x60a5fa, 0x2563eb),
        Status::NeedsAttention => (0xf59e0b, 0xc2700a),
        Status::InReview => (0xa78bfa, 0x7c3aed),
        Status::ReadyForMerge => (0xf472b6, 0xdb2777),
        Status::Done => (0x34d399, 0x059669),
    };
    Color::srgb(if dark() { dark_ink } else { light_ink })
}

/// Text sizes: the web board's, in pixels.
pub mod type_ {
    use rune::tok::TextStyle;

    pub const TITLE: TextStyle = TextStyle::new(14.0, 600.0);
    pub const BODY: TextStyle = TextStyle::new(13.0, 400.0).lh(18.0);
    pub const NAV: TextStyle = TextStyle::new(13.0, 400.0);
    /// What an agent writes, and a person.
    pub const MESSAGE: TextStyle = TextStyle::new(14.0, 400.0).lh(22.4);
    pub const BUBBLE: TextStyle = TextStyle::new(13.5, 400.0).lh(21.0);
    pub const TOOL: TextStyle = TextStyle::new(12.5, 400.0);
    pub const TOOL_CODE: TextStyle = TextStyle::new(12.0, 400.0).mono();
    pub const SMALL: TextStyle = TextStyle::new(12.0, 400.0).lh(18.0);
    pub const FAINT: TextStyle = TextStyle::new(11.0, 400.0);
    pub const KEY: TextStyle = TextStyle::new(11.0, 400.0).mono();
    pub const HEADING: TextStyle = TextStyle::new(11.0, 600.0);
    pub const BUTTON: TextStyle = TextStyle::new(12.0, 500.0);
    pub const CODE: TextStyle = TextStyle::new(12.0, 400.0).lh(18.0).mono();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tint_is_the_one_a_browser_draws() {
        // Chrome has 0x1d1a29: green is 26.5, which it rounds down.
        assert_eq!(tint(Color::srgb(0x0e0e12), Color::srgb(0xa78bfa), 0.1), Color::srgb(0x1d1b29));
        assert_eq!(tint(Color::srgb(0x16161d), Color::srgb(0xa78bfa), 0.0), Color::srgb(0x16161d));
    }

    #[test]
    fn a_tint_is_worn_by_the_grounds_and_the_accents_alone() {
        let plain = (bg(), accent(), red());
        set(Look { dark: true, tint: Some(0x34d399) });
        assert!(bg() != plain.0 && accent() != plain.1 && red() == plain.2);
        set(Look { dark: true, tint: None });
        assert_eq!((bg(), accent(), red()), plain);
    }
}
