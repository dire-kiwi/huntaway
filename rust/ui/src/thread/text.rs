//! Text on lines of a fractional height (`text-[13.5px]` on 1.5 is 20.25px a line), as Chromium lays it out: GPUI's
//! own text rounds a line's height to a whole pixel, so a user's message of eight lines would be two pixels short. This
//! lays the text out with huntaway-markdown's inline layout (lines broken as a browser breaks them, on its baselines)
//! and gives its box the nearest whole height (GPUI's measured boxes are whole pixels), drawing the lines where
//! Chromium draws them inside it. What its box's height leaves out of the text's (a fraction of a pixel) is told to its
//! row's [`Drift`], so the rows under it can make up for it.
//!
//! Its white space is `pre-wrap`'s, as the thread's texts have it: each line of the text is a paragraph of its own, its
//! spaces kept; or (`Look::normal`) collapsed into one paragraph. A word too long for a line runs past its box, or is
//! broken where the line ends (`Look::breaks`).
//!
//! Its text can be selected ([`FracText::selectable`]) with the rest of the page's (huntaway-markdown's `select`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    App, Bounds, CursorStyle, Element, ElementId, FontWeight, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, LayoutId, Pixels, SharedString, Style, TextAlign,
    Window, point, px, size,
};
use huntaway_markdown::inline::{self, Atom, Breaks, Layout, Paragraph, Placed, RunStyle};
use huntaway_markdown::select::{Area, Selectable, Shape};

use super::tools::snap;

/// How the text looks.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub family: &'static str,
    pub size: f32,
    pub line_height: f32,
    pub color: Hsla,
    pub italic: bool,
    pub align: TextAlign,
    /// `white-space: normal`: line breaks and runs of spaces are a space each.
    pub normal: bool,
    /// When a word too long for a line is broken.
    pub breaks: Breaks,
    /// Struck through (a done todo).
    pub strike: bool,
}

impl Look {
    pub fn new(family: &'static str, size: f32, line_height: f32, color: impl Into<Hsla>) -> Look {
        Look {
            family,
            size,
            line_height,
            color: color.into(),
            italic: false,
            align: TextAlign::Left,
            normal: false,
            breaks: Breaks::Never,
            strike: false,
        }
    }

    pub fn italic(mut self, italic: bool) -> Look {
        self.italic = italic;
        self
    }

    pub fn center(mut self) -> Look {
        self.align = TextAlign::Center;
        self
    }

    pub fn normal(mut self) -> Look {
        self.normal = true;
        self
    }

    pub fn breaks(mut self, breaks: Breaks) -> Look {
        self.breaks = breaks;
        self
    }
}

/// How far a row's boxes are from Chromium's height for it: the sum of what each of its texts' boxes leaves out (a
/// text 20.25px tall in a box of 20 adds 0.25). Shared by the texts of one row, each with a cell of its own, in the
/// order they're drawn, top down (a text is measured more than once; its last measure is what counts).
#[derive(Clone, Default)]
pub struct Drift {
    cells: Rc<RefCell<Vec<Rc<Cell<f32>>>>>,
    /// How far below its box Chromium's row starts (a fraction of a pixel, either way).
    offset: f32,
}

impl Drift {
    /// A row's, whose box starts `offset` above where Chromium's does.
    pub fn starting_at(offset: f32) -> Drift {
        Drift {
            offset,
            ..Drift::default()
        }
    }

    /// How far Chromium's is below GPUI's at this point of the row, as drawn so far.
    pub fn now(&self) -> f32 {
        self.offset + self.total()
    }

    /// A cell for one more text's part: its place among the row's texts.
    fn cell(&self) -> usize {
        let mut cells = self.cells.borrow_mut();
        cells.push(Rc::new(Cell::new(0.)));
        cells.len() - 1
    }

    /// Where text `i` starts, as [`Self::now`].
    fn before(&self, i: usize) -> f32 {
        self.offset
            + self.cells.borrow()[..i]
                .iter()
                .map(|c| c.get())
                .sum::<f32>()
    }

    /// The whole pixels a text `height` tall gets as part `i`, which is then what they leave out (nothing for one its
    /// box scrolls past `most`).
    fn fit(&self, i: usize, height: f32, most: f32) -> f32 {
        let before = self.before(i);
        let (h, left) = if height > most {
            (height.round(), 0.)
        } else {
            let h = snap(before + height) - snap(before);
            (h, height - h)
        };
        self.cells.borrow()[i].set(left);
        h
    }

    /// Adds a part known without laying anything out, after what's drawn so far.
    pub fn add(&self, d: f32) {
        self.cells.borrow_mut().push(Rc::new(Cell::new(d)));
    }

    /// What the row's boxes leave out of its height.
    pub fn total(&self) -> f32 {
        self.cells.borrow().iter().map(|c| c.get()).sum::<f32>()
    }
}

/// The paragraphs laid out at a width: each one's top and layout, the height and the widest line.
type Laid = (Rc<Vec<(f32, Rc<Layout>)>>, f32, f32);

/// The text's paragraphs and, once laid out at a width, their layouts.
struct State {
    /// The text, for the accessibility mirror.
    text: SharedString,
    paras: Vec<Paragraph>,
    laid: RefCell<Option<(f32, Laid)>>,
}

impl State {
    fn laid(&self, width: Option<f32>, window: &Window) -> Laid {
        let w = width.unwrap_or(f32::INFINITY);
        if let Some((at, l)) = self.laid.borrow().as_ref()
            && (*at - w).abs() < 0.02
        {
            return l.clone();
        }
        let mut y = 0.;
        let mut widest: f32 = 0.;
        let mut out = vec![];
        for p in &self.paras {
            let l = Rc::new(inline::layout(p, width, window));
            widest = widest.max(l.content_width);
            let h = l.height;
            out.push((y, l));
            y += h;
        }
        let laid = (Rc::new(out), y, widest);
        *self.laid.borrow_mut() = Some((w, laid.clone()));
        laid
    }
}

/// `text` in `look`, its lines kept and wrapped (see the module).
pub struct FracText {
    state: Rc<State>,
    drift: Option<(Drift, usize)>,
    /// The height its box scrolls it past, which takes no part in the row's drift.
    most: f32,
    /// What it's selected as part of, and its first line's block in it.
    area: Option<(Area, usize)>,
}

impl FracText {
    /// Tells `drift` what its box leaves out of its height: as if none of its lines wrapped until it's laid out, as
    /// the rows under it are given their heights before that. After [`Self::at_most`].
    pub fn drift(mut self, drift: &Drift) -> Self {
        let i = drift.cell();
        let height: f32 = self.state.paras.iter().map(|p| p.line_height).sum();
        drift.fit(i, height, self.most);
        self.drift = Some((drift.clone(), i));
        self
    }

    /// It's in a box that scrolls it past `most`.
    pub fn at_most(mut self, most: f32) -> Self {
        self.most = most;
        self
    }

    /// Its text can be selected, as `id` (its own in the page).
    pub fn selectable(mut self, id: impl Into<SharedString>) -> Selectable {
        let lines: Vec<SharedString> = self
            .state
            .paras
            .iter()
            .map(|p| p.text.clone().into())
            .collect();
        let area = Area::new(id, Rc::new(lines));
        self.area = Some((area.clone(), 0));
        area.wrap(self)
    }

    /// Its text can be selected as part of `area`'s, its lines the blocks from `first`.
    pub fn part_of(mut self, area: &Area, first: usize) -> Self {
        self.area = Some((area.clone(), first));
        self
    }
}

pub fn frac_text(text: impl Into<SharedString>, look: Look) -> FracText {
    let text: SharedString = text.into();
    let style = RunStyle {
        family: look.family.into(),
        weight: FontWeight::NORMAL,
        italic: look.italic,
        size: look.size,
        color: look.color,
        underline: false,
        strike: look.strike,
        code: None,
        raise: 0.,
        link: None,
    };
    let paras = if look.normal {
        let mut p = Paragraph::new(
            vec![Atom::Text(text.to_string(), style.clone())],
            style.font(),
            look.size,
            look.line_height,
            look.align,
            false,
        );
        p.break_words = look.breaks;
        vec![p]
    } else {
        text.split('\n')
            .map(|line| {
                let line = line.strip_suffix('\r').unwrap_or(line);
                Paragraph::pre_wrap(line, &style, look.line_height, look.align, look.breaks)
            })
            .collect()
    };
    FracText {
        state: Rc::new(State {
            text: text.clone(),
            paras,
            laid: RefCell::new(None),
        }),
        drift: None,
        most: f32::INFINITY,
        area: None,
    }
}

impl Element for FracText {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, ()) {
        let state = self.state.clone();
        let (drift, most) = (self.drift.clone(), self.most);
        let id =
            window.request_measured_layout(Style::default(), move |known, available, window, _| {
                // Its min-content width is its longest word's: laid out at no width, a word a line.
                let width = known.width.map(|w| w.as_f32()).or(match available.width {
                    gpui::AvailableSpace::Definite(w) => Some(w.as_f32()),
                    gpui::AvailableSpace::MinContent => Some(0.),
                    gpui::AvailableSpace::MaxContent => None,
                });
                let (_, height, widest) = state.laid(width, window);
                let w = known.width.map_or(widest.ceil(), |w| w.as_f32());
                // A whole pixel (GPUI takes a measured box's height up to the next one): the nearest, or with texts
                // above it in its row, where its bottom is nearest Chromium's once theirs are counted (a column of
                // code blocks 35.4px tall is 35, 36, 35… as Chromium snaps them).
                let h = match &drift {
                    Some((d, i)) => d.fit(*i, height, most),
                    None => height.round(),
                };
                size(px(w), px(h))
            });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) -> Option<Hitbox> {
        huntaway_a11y::leaf(
            huntaway_a11y::text_node(self.state.text.clone()),
            bounds,
            window,
        );
        self.area
            .is_some()
            .then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal))
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Option<Hitbox>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(h) = hitbox {
            window.set_cursor_style(CursorStyle::IBeam, h);
        }
        let (laid, _, _) = self
            .state
            .laid(Some(bounds.size.width.as_f32() + 0.01), window);
        let shown = window.content_mask().bounds;
        for (i, (top, layout)) in laid.iter().enumerate() {
            let origin = bounds.origin + point(px(0.), px(*top));
            let at = Bounds::new(origin, size(bounds.size.width, px(layout.height)));
            let selected = self.area.as_ref().and_then(|(a, first)| {
                let layout = layout.clone();
                a.place(first + i, Shape::Inline(Placed { bounds: at, layout }));
                a.selected(first + i, self.state.paras[i].text.len())
            });
            if at.bottom() >= shown.top() && at.top() <= shown.bottom() {
                let color = huntaway_markdown::style::selection();
                inline::paint(layout, origin, selected.as_ref(), color, window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The rows under a code block are given their heights before it's laid out.
    #[test]
    fn a_text_counts_in_the_drift_before_its_laid_out() {
        let look = Look::new("x", 12., 17.4, gpui::black());
        let d = Drift::default();
        let _one = frac_text("a", look.clone()).drift(&d);
        assert!((d.now() - 0.4).abs() < 0.001, "{}", d.now());
        let _two = frac_text("a\nb", look.clone()).drift(&d);
        assert!((d.now() - 0.2).abs() < 0.001, "{}", d.now());
        // One its box scrolls takes no part.
        let _long = frac_text("a\nb\nc", look).at_most(30.).drift(&d);
        assert!((d.now() - 0.2).abs() < 0.001, "{}", d.now());
    }

    #[test]
    fn a_text_is_its_lines_with_their_spaces_or_one_collapsed() {
        let look = Look::new("x", 14., 20., gpui::black());
        let texts = |t: &str, look: Look| -> Vec<String> {
            let f = frac_text(t.to_owned(), look);
            f.state.paras.iter().map(|p| p.text.clone()).collect()
        };
        assert_eq!(texts("a  b\r\n\n\tc", look.clone()), ["a  b", "", "\tc"]);
        assert_eq!(texts("a  b\n\n c ", look.normal()), ["a b c"]);
    }
}
