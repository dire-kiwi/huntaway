//! Colours, spacing and text styles, the same as apps/mobile/src/theme.ts and the `s` styles of its components/ui.tsx.

use huntaway_client::model::Status;
use rune::Color;

fn c(hex: u32) -> Color {
    Color::srgb(hex)
}

macro_rules! colors {
    ($($name:ident = $hex:literal;)*) => { $(pub fn $name() -> Color { c($hex) })* };
}

colors! {
    bg = 0x0b0b0e;
    panel = 0x111116;
    panel2 = 0x16161d;
    raised = 0x1c1c25;
    line = 0x24242e;
    line_strong = 0x33333f;
    fg = 0xe6e6ec;
    muted = 0x9a9aab;
    faint = 0x6b6b7b;
    accent = 0x7c7cf8;
    accent_strong = 0x6366f1;
    red = 0xf87171;
    amber = 0xf59e0b;
    green = 0x34d399;
    blue = 0x60a5fa;
}

pub fn status_color(status: Status) -> Color {
    c(match status {
        Status::Backlog => 0x5f5f6e,
        Status::Todo => 0x8b8b9c,
        Status::InProgress => 0x60a5fa,
        Status::NeedsAttention => 0xf59e0b,
        Status::InReview => 0xa78bfa,
        Status::ReadyForMerge => 0xf472b6,
        Status::Done => 0x34d399,
    })
}

pub mod space {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 24.0;
}

pub mod radius {
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const PILL: f32 = 999.0;
}

pub mod type_ {
    use rune::tok::TextStyle;
    pub const HEADER: TextStyle = TextStyle::new(22.0, 700.0);
    pub const SHEET_TITLE: TextStyle = TextStyle::new(17.0, 700.0);
    pub const TITLE: TextStyle = TextStyle::new(16.0, 600.0).lh(21.0);
    /// What the person and the agent write in a thread.
    pub const MESSAGE: TextStyle = TextStyle::new(16.0, 400.0).lh(23.0);
    pub const BODY: TextStyle = TextStyle::new(15.0, 400.0).lh(21.0);
    pub const BUTTON: TextStyle = TextStyle::new(15.0, 600.0);
    pub const MUTED: TextStyle = TextStyle::new(14.0, 400.0).lh(19.0);
    pub const LABEL: TextStyle = TextStyle::new(13.0, 600.0);
    pub const FAINT: TextStyle = TextStyle::new(12.0, 400.0);
    pub const PILL: TextStyle = TextStyle::new(12.0, 600.0);
    pub const CODE: TextStyle = TextStyle::new(13.0, 400.0).lh(19.0).mono();
}
