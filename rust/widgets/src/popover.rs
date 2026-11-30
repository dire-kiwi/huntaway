//! What the floating primitives share: where the element they open from is (its bounds as last drawn), and their
//! panel's look.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, Bounds, Div, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Styled, Window, anchored, canvas, div, point, prelude::*, px,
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
    layer(
        priority,
        anchored()
            .attach(target, corner)
            .anchor(anchor)
            .offset(point(px(offset.0), px(offset.1)))
            .snap_to_window_with_margin(px(margin))
            .child(panel),
    )
}

/// `panel` floated over everything with its top left at `at` (a window position), kept 4px inside the window.
pub fn float_at(
    at: gpui::Point<Pixels>,
    priority: usize,
    panel: impl IntoElement,
) -> impl IntoElement {
    layer(
        priority,
        anchored()
            .position(at)
            .snap_to_window_with_margin(px(4.))
            .child(panel),
    )
}

thread_local! {
    /// The priority of the [`layer`] being prepainted (0 outside any).
    static LAYER: Cell<usize> = const { Cell::new(0) };
}

/// `child` drawn over the page as `deferred(child).priority(priority)` is, but over the layer it's in (a dialog's help or
/// select list over the dialog): its priority is added to that layer's. GPUI prepaints a deferred element inside another
/// after it, so its hitboxes are over the outer one's, but paints them all in priority order: a help (3) in a dialog
/// (10) was drawn under the dialog while it took the presses on its place, a press on its ? among them.
pub fn layer(priority: usize, child: impl IntoElement) -> Layer {
    let at = Rc::new(Cell::new(priority));
    Layer {
        priority,
        at: at.clone(),
        child: Some(
            InLayer {
                at,
                child: child.into_any_element(),
            }
            .into_any_element(),
        ),
    }
}

/// See [`layer`].
pub struct Layer {
    priority: usize,
    /// The priority it's drawn at, over the layer it's in, for the layers in it.
    at: Rc<Cell<usize>>,
    child: Option<AnyElement>,
}

impl Element for Layer {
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
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let child = self.child.as_mut().expect("a layer is laid out once");
        (child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        let priority = LAYER.with(Cell::get) + self.priority;
        self.at.set(priority);
        let child = self.child.take().expect("a layer is prepainted once");
        let offset = window.element_offset();
        window.defer_draw(child, offset, priority, None);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

/// A [`layer`]'s child, as it's drawn: the layers in it are over it.
struct InLayer {
    at: Rc<Cell<usize>>,
    child: AnyElement,
}

impl Element for InLayer {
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
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let outer = LAYER.with(|l| l.replace(self.at.get()));
        self.child.prepaint(window, cx);
        LAYER.with(|l| l.set(outer));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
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
