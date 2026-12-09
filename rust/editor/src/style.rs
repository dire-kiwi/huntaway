//! How an input looks: the React inputs' Tailwind classes (apps/web: `ui/controls.tsx`'s `Input` and `Textarea`, the
//! board's search box, the new task dialog's description, the composer), as GPUI values.

use gpui::{Edges, Hsla, Pixels, Rgba, SharedString, px, rgb};

/// apps/web/src/index.css's `@theme` colours as the board has them now: huntaway-ui's theme.rs has the same, with the
/// active profile's tint, and gives them to this crate, which sits under it ([`set_palette`](colors::set_palette)).
pub mod colors {
    use std::cell::Cell;

    use gpui::{Hsla, Rgba, rgb};

    /// index.css's colours, in its order: bg, panel, panel-2, raised, line, line-strong, fg, muted, faint, accent.
    pub type Palette = [Rgba; 10];

    thread_local! {
        static PALETTE: Cell<Option<Palette>> = const { Cell::new(None) };
    }

    /// The colours in use: the stock ones until [`set_palette`].
    pub fn palette() -> Palette {
        PALETTE.with(Cell::get).unwrap_or_else(|| {
            [
                0x0b0b0e, 0x111116, 0x16161d, 0x1c1c25, 0x24242e, 0x33333f, 0xe6e6ec, 0x9a9aab,
                0x6b6b7b, 0x7c7cf8,
            ]
            .map(rgb)
        })
    }

    /// Uses `palette` from now on. Fields made before take it as they're next drawn.
    pub fn set_palette(palette: Palette) {
        PALETTE.with(|p| p.set(Some(palette)));
    }

    /// `color`, if it's one of `from`'s (at any alpha), as `to` has it.
    pub fn moved(color: Hsla, from: &Palette, to: &Palette) -> Hsla {
        from.iter()
            .position(|c| {
                let c: Hsla = (*c).into();
                (c.h, c.s, c.l) == (color.h, color.s, color.l)
            })
            .map_or(color, |i| Hsla {
                a: color.a,
                ..to[i].into()
            })
    }

    pub fn bg() -> Rgba {
        palette()[0]
    }
    pub fn panel() -> Rgba {
        palette()[1]
    }
    pub fn panel_2() -> Rgba {
        palette()[2]
    }
    pub fn raised() -> Rgba {
        palette()[3]
    }
    pub fn line() -> Rgba {
        palette()[4]
    }
    pub fn line_strong() -> Rgba {
        palette()[5]
    }
    pub fn fg() -> Rgba {
        palette()[6]
    }
    pub fn muted() -> Rgba {
        palette()[7]
    }
    pub fn faint() -> Rgba {
        palette()[8]
    }
    pub fn accent() -> Rgba {
        palette()[9]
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

    /// Its colours, those of palette `from` changed to `to`'s.
    pub fn repaint(&mut self, from: &colors::Palette, to: &colors::Palette) {
        for c in [
            Some(&mut self.text),
            Some(&mut self.placeholder),
            Some(&mut self.selection),
            Some(&mut self.caret),
            self.background.as_mut(),
            self.border.as_mut(),
            self.focus_border.as_mut(),
            self.filled_border.as_mut(),
            self.ring.as_mut().map(|(_, c)| c),
        ]
        .into_iter()
        .flatten()
        {
            *c = colors::moved(*c, from, to);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_takes_another_palette() {
        let stock = colors::palette();
        let mut green = stock;
        green[1] = rgb(0x0f1511);
        green[9] = rgb(0x22c55e);
        let mut s = InputStyle::field();
        s.text = rgb(0xff0000).into();
        s.repaint(&stock, &green);
        assert_eq!(s.background, Some(rgb(0x0f1511).into()));
        assert_eq!(s.focus_border, Some(alpha(rgb(0x22c55e), 0.6)));
        assert_eq!(s.text, rgb(0xff0000).into(), "one of its own stays");
        s.repaint(&green, &stock);
        assert_eq!(s.focus_border, InputStyle::field().focus_border);
    }
}
