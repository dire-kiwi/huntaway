//! How an input looks: the React inputs' Tailwind classes (apps/web: `ui/controls.tsx`'s `Input` and `Textarea`, the
//! board's search box, the new task dialog's description, the composer), as GPUI values.

use gpui::{Edges, Hsla, Pixels, Rgba, SharedString, px, rgb};

/// apps/web/src/index.css's `@theme` colours (huntaway-ui's theme.rs has the same; this crate sits under it).
pub mod colors {
    use gpui::{Hsla, Rgba, rgb};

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
    pub fn line_strong() -> Rgba {
        rgb(0x33333f)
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

    /// `color` at `alpha` (Tailwind's `color/alpha`).
    pub fn alpha(color: Rgba, alpha: f32) -> Hsla {
        let mut c: Hsla = color.into();
        c.a *= alpha;
        c
    }
}

use colors::*;

/// The web UI's sans (huntaway-ui's `theme::SANS`): what a Linux browser draws for its `Inter, … sans-serif`.
pub const SANS: &str = "Liberation Sans";
/// The web UI's mono (huntaway-ui's `theme::MONO`).
pub const MONO: &str = "JetBrainsMono Nerd Font";

/// The look of a field: its text, and the box around it (which an owner may leave out and draw itself, as the
/// composer does).
#[derive(Clone, Debug)]
pub struct InputStyle {
    pub font_family: SharedString,
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub text: Hsla,
    pub placeholder: Hsla,
    /// The selection's background (`::selection`).
    pub selection: Hsla,
    /// Whether the selection is drawn over the text rather than under it: the new task dialog's description, whose
    /// text is drawn by a mirror under its transparent text area, so its selection tints the text.
    pub selection_over_text: bool,
    pub caret: Hsla,
    pub padding: Edges<Pixels>,
    /// A single-line field's height, its text centred in it (`h-8`).
    pub height: Option<Pixels>,
    /// The box's width, and its width while focused (the search box's `w-36 focus:w-56`); `None` fills its parent.
    pub width: Option<Pixels>,
    pub focus_width: Option<Pixels>,
    pub background: Option<Hsla>,
    pub border: Option<Hsla>,
    /// The border while focused (`focus:border-accent/60`).
    pub focus_border: Option<Hsla>,
    /// The border while it has text (the search box's `border-accent/50`).
    pub filled_border: Option<Hsla>,
    pub radius: Pixels,
    /// The focus ring: its width and colour (`focus:ring-2 focus:ring-accent/15`).
    pub ring: Option<(Pixels, Hsla)>,
    /// A text area's least height, in lines (`rows`).
    pub min_lines: usize,
    /// A text area's greatest height, padding included (`max-h-[260px]`); past it, it scrolls.
    pub max_height: Option<Pixels>,
}

impl InputStyle {
    /// `ui/controls.tsx`'s `Input`: `h-8 rounded-md border border-line bg-panel px-2.5 text-[13px] text-fg
    /// placeholder:text-faint focus:border-accent/60 focus:ring-2 focus:ring-accent/15`.
    pub fn field() -> Self {
        Self {
            font_family: SANS.into(),
            font_size: px(13.),
            // Preflight's `line-height: 1.5`, inherited.
            line_height: px(19.5),
            text: fg().into(),
            placeholder: faint().into(),
            // index.css's `::selection`: the accent at 40%.
            selection: alpha(accent(), 0.4),
            selection_over_text: false,
            caret: fg().into(),
            padding: Edges {
                top: px(0.),
                right: px(10.),
                bottom: px(0.),
                left: px(10.),
            },
            height: Some(px(32.)),
            width: None,
            focus_width: None,
            background: Some(panel().into()),
            border: Some(line().into()),
            focus_border: Some(alpha(accent(), 0.6)),
            filled_border: None,
            radius: px(6.),
            ring: Some((px(2.), alpha(accent(), 0.15))),
            min_lines: 1,
            max_height: None,
        }
    }

    /// The board's search box (`board/BoardControls.tsx`): `h-7 w-36 rounded-md border bg-panel pr-6 pl-7
    /// text-[12.5px] focus:w-56 focus:border-accent/60`, its border `accent/50` while it has text. The owner draws
    /// the search icon in the left padding.
    pub fn search() -> Self {
        Self {
            font_size: px(12.5),
            line_height: px(18.75),
            padding: Edges {
                top: px(0.),
                right: px(24.),
                bottom: px(0.),
                left: px(28.),
            },
            height: Some(px(28.)),
            width: Some(px(144.)),
            focus_width: Some(px(224.)),
            filled_border: Some(alpha(accent(), 0.5)),
            ring: None,
            ..Self::field()
        }
    }

    /// `ui/controls.tsx`'s `Textarea`: `rounded-md border border-line bg-panel px-2.5 py-2 text-[13px]`, the focus as
    /// `Input`'s.
    pub fn textarea() -> Self {
        Self {
            padding: Edges {
                top: px(8.),
                right: px(10.),
                bottom: px(8.),
                left: px(10.),
            },
            height: None,
            min_lines: 2,
            ..Self::field()
        }
    }

    /// The new task dialog's description (`newTask/Editor.tsx`): `px-2.5 py-2 text-[13px] leading-[1.6]`, eight rows,
    /// `selection:bg-accent/30`, in a box with `Input`'s border, background and focus.
    pub fn description() -> Self {
        let lines = 8;
        Self {
            line_height: px(13. * 1.6),
            selection: alpha(accent(), 0.3),
            selection_over_text: true,
            min_lines: lines,
            // `rows={8}`, resized only by hand: past eight rows it scrolls.
            max_height: Some(px(13. * 1.6 * lines as f32 + 16. + 2.)),
            ..Self::textarea()
        }
    }

    /// The composer's text area (`thread/Composer.tsx`): `max-h-[260px] bg-transparent px-4 pt-3 pb-1 text-[13.5px]`,
    /// one row growing with its text; the rounded box around it is the composer's.
    pub fn composer() -> Self {
        Self {
            font_size: px(13.5),
            line_height: px(20.25),
            padding: Edges {
                top: px(12.),
                right: px(16.),
                bottom: px(4.),
                left: px(16.),
            },
            height: None,
            background: None,
            border: None,
            focus_border: None,
            ring: None,
            radius: px(0.),
            min_lines: 1,
            max_height: Some(px(260.)),
            ..Self::field()
        }
    }

    /// The box's border width: 1px when it has a border.
    pub fn border_width(&self) -> Pixels {
        if self.border.is_some() {
            px(1.)
        } else {
            px(0.)
        }
    }
}

/// The completion list's look: `rounded-lg border border-line-strong bg-panel-2 p-1 shadow-xl shadow-black/50`, its
/// rows `rounded-md px-2 py-1 text-[12.5px]`, lit `bg-raised text-fg`, else `text-muted`.
pub struct MenuColors;

impl MenuColors {
    pub fn background() -> Rgba {
        panel_2()
    }
    pub fn border() -> Rgba {
        line_strong()
    }
    pub fn lit() -> Rgba {
        raised()
    }
    pub fn text() -> Rgba {
        muted()
    }
    pub fn lit_text() -> Rgba {
        fg()
    }
    pub fn code() -> Rgba {
        accent()
    }
    pub fn faint() -> Rgba {
        faint()
    }
    pub fn shadow() -> Hsla {
        alpha(rgb(0x000000), 0.5)
    }
}
