//! What the floating primitives share: where the element they open from is (its bounds as last drawn), and their
//! panel's look.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Anchor, Bounds, Div, IntoElement, Pixels, Styled, anchored, canvas, deferred, div, point,
    prelude::*, px,
};

use crate::theme;

/// Where an element was last drawn, in the window: put [`Measured::measure`] in it.
#[derive(Clone, Default)]
pub struct Measured(Rc<Cell<Option<Bounds<Pixels>>>>);

impl Measured {
    /// An element that fills its parent (which must be `relative`) and keeps the parent's bounds each frame; when they
    /// change, the window is drawn again, so what floats from it follows it.
    pub fn measure(&self) -> impl IntoElement {
        self.measure_bordered(0.)
    }

    /// [`Measured::measure`] for a parent with a border `border` px wide: an absolute child fills its padding box, and
    /// this keeps its border box.
    pub fn measure_bordered(&self, border: f32) -> impl IntoElement {
        let cell = self.0.clone();
        canvas(
            move |bounds, window, cx| {
                if cell.replace(Some(bounds)) != Some(bounds) {
                    window.defer(cx, |window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top(px(-border))
        .left(px(-border))
        .right(px(-border))
        .bottom(px(-border))
    }

    pub fn get(&self) -> Option<Bounds<Pixels>> {
        self.0.get()
    }
}

/// `panel` floated over everything at `corner` of `target`, its `anchor` corner there, moved by `offset`: flipped to
/// the target's other side when it doesn't fit, and kept `margin` inside the window.
pub fn float(
    target: Bounds<Pixels>,
    corner: Anchor,
    anchor: Anchor,
    offset: (f32, f32),
    margin: f32,
    priority: usize,
    panel: impl IntoElement,
) -> impl IntoElement {
    deferred(
        anchored()
            .attach(target, corner)
            .anchor(anchor)
            .offset(point(px(offset.0), px(offset.1)))
            .snap_to_window_with_margin(px(margin))
            .child(panel),
    )
    .priority(priority)
}

/// `panel` floated over everything with its top left at `at` (a window position), kept 4px inside the window.
pub fn float_at(
    at: gpui::Point<Pixels>,
    priority: usize,
    panel: impl IntoElement,
) -> impl IntoElement {
    deferred(
        anchored()
            .position(at)
            .snap_to_window_with_margin(px(4.))
            .child(panel),
    )
    .priority(priority)
}

/// The panel of a menu or a select's list: `rounded-lg border border-line bg-panel p-1 shadow-2xl shadow-black/50`.
pub fn menu_panel() -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(8.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::panel())
        .p(px(4.))
        .text_color(theme::fg())
        .shadow(theme::shadow_2xl(0.5))
}
