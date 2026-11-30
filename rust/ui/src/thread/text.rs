//! Text on lines of a fractional height (`text-[13.5px]` on 1.5 is 20.25px a line), as Chromium lays it out: GPUI's
//! own text rounds a line's height to a whole pixel, so a user's message of eight lines would be two pixels short. This
//! lays the text out with huntaway-markdown's inline layout (lines broken as a browser breaks them, on its baselines)
//! and gives its box the nearest whole height (GPUI's measured boxes are whole pixels), drawing the lines where
//! Chromium draws them inside it. What its box's height leaves out of the text's (a fraction of a pixel) is told to its
//! row's [`Drift`], so the rows under it can make up for it.
//!
//! `white-space: pre-wrap` as the thread uses it: each line of the text a paragraph of its own, an empty one a line's
//! height; in prose, spaces in a line are collapsed (which pre-wrap wouldn't do); in code (`pre`), they're kept and a
//! line doesn't wrap.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    App, Bounds, Element, ElementId, FontStyle, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, LayoutId, Pixels, SharedString, Style, TextAlign, Window, point, px, size,
};
use huntaway_markdown::inline::{self, Atom, Layout, Paragraph, RunStyle};

/// How the text looks.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub family: &'static str,
    pub size: f32,
    pub line_height: f32,
    pub color: Hsla,
    pub italic: bool,
    pub align: TextAlign,
    /// Code: spaces kept, lines not wrapped.
    pub pre: bool,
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
            pre: false,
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

    pub fn pre(mut self) -> Look {
        self.pre = true;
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

    fn set(&self, i: usize, d: f32) {
        self.cells.borrow()[i].set(d);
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

/// The text's paragraphs (None for an empty line) and, once laid out at a width, their layouts.
struct State {
    /// The text, for the accessibility mirror.
    text: SharedString,
    paras: Vec<Option<Paragraph>>,
    line_height: f32,
    laid: RefCell<Option<(f32, Laid)>>,
}

impl State {
    fn laid(&self, width: Option<f32>, window: &Window) -> Laid {
        let w = width.unwrap_or(f32::INFINITY);
        if let Some((at, l)) = self.laid.borrow().as_ref()
            && (*at - w).abs() < 0.01
        {
            return l.clone();
        }
        let mut y = 0.;
        let mut widest: f32 = 0.;
        let mut out = vec![];
        for p in &self.paras {
            match p {
                Some(p) => {
                    let l = Rc::new(inline::layout(p, width, window));
                    widest = widest.max(l.content_width);
                    let h = l.height;
                    out.push((y, l));
                    y += h;
                }
                None => y += self.line_height,
            }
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
}

impl FracText {
    /// Tells `drift` what its box leaves out of its height.
    pub fn drift(mut self, drift: &Drift) -> Self {
        self.drift = Some((drift.clone(), drift.cell()));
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
    let mut font = gpui::font(look.family);
    if look.italic {
        font.style = FontStyle::Italic;
    }
    let paras = text
        .split('\n')
        .map(|line| {
            let empty = if look.pre {
                line.is_empty()
            } else {
                line.trim().is_empty()
            };
            (!empty).then(|| {
                Paragraph::new(
                    vec![Atom::Text(line.to_owned(), style.clone())],
                    font.clone(),
                    look.size,
                    look.line_height,
                    look.align,
                    look.pre,
                )
            })
        })
        .collect();
    FracText {
        state: Rc::new(State {
            text: text.clone(),
            paras,
            line_height: look.line_height,
            laid: RefCell::new(None),
        }),
        drift: None,
    }
}

impl Element for FracText {
    type RequestLayoutState = ();
    type PrepaintState = ();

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
        let drift = self.drift.clone();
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
                    Some((d, i)) => {
                        let before = d.before(*i);
                        let h = (before + height).round() - before.round();
                        d.set(*i, height - h);
                        h
                    }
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
    ) {
        huntaway_a11y::leaf(
            huntaway_a11y::text_node(self.state.text.clone()),
            bounds,
            window,
        );
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let (laid, _, _) = self
            .state
            .laid(Some(bounds.size.width.as_f32() + 0.01), window);
        for (top, layout) in laid.iter() {
            let origin = bounds.origin + point(px(0.), px(*top));
            inline::paint(layout, origin, None, Hsla::transparent_black(), window, cx);
        }
    }
}
