//! HE-140 (apps/web's layout/WindowControls.tsx and index.css's `.drag`): the desktop app's windows have no title bar.
//! The top bars move the window, and keep room for its buttons, which sit over the top of the page: on the left on
//! macOS, over the sidebar's top bar, and on the right on Windows and Linux, over the page's. In a browser, in full
//! screen, or on a tiling desktop (no buttons) there are none, and nothing takes any room.
//!
//! A page's top bar ends with [`bar_end`] (`.children(window_controls::bar_end(20.))`): the bar moves the window, but
//! not what is on it (the controls huntaway-a11y knows, as the page's CSS leaves out `button`, `a`, `input`…, and a
//! [`no_drag`]'s parent) or over it (what occludes it, as `.fixed`), with room for the buttons after its last child.
//!
//! What the window is comes from a [`WindowHost`]: the web build's (rust/web's `window`) reads the Electron app's window
//! controls overlay and puts the [`areas`](WindowHost::areas) in the page as `app-region: drag` boxes; the native app's
//! (rust/desktop's `title_bar`) moves its window itself. With no host, or one that isn't [`on`](WindowHost::on), these
//! elements do nothing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Style, Window, div, point, prelude::*, px, size,
};
use huntaway_a11y::{Placed, Role};

/// The height of the top bars (`h-12`): the buttons are centred in it.
pub const TOP_BAR: f32 = 48.;

/// An end of a top bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// What the window's buttons take of the top of the page, in pixels: their width on each side and the title bar's
/// height (`env(titlebar-area-height)`). All 0 with none.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Overlay {
    pub left: f32,
    pub right: f32,
    pub height: f32,
}

impl Overlay {
    /// The overlay of a page `page_width` wide whose title bar area (what the buttons leave) is `width` wide from `x`,
    /// and `height` high (`navigator.windowControlsOverlay.getTitlebarAreaRect()`).
    pub fn of_area(x: f32, width: f32, height: f32, page_width: f32) -> Self {
        if width == 0. {
            return Self::default();
        }
        Self {
            left: x.round().max(0.),
            right: (page_width - x - width).round().max(0.),
            height,
        }
    }
}

/// The platform's window: see the module.
pub trait WindowHost {
    /// Whether its window is moved by the page's top bars (it has no title bar of its own).
    fn on(&self, window: &Window) -> bool;
    /// What its buttons take of the top of the page.
    fn overlay(&self, window: &Window) -> Overlay;
    /// Where the window can be moved by, after each frame: the bars without what is on them and over them. Only asked
    /// of a host that [`takes_areas`](Self::takes_areas).
    fn areas(&self, _areas: Vec<Bounds<Pixels>>) {}
    /// Whether the window system moves the window, from the [`areas`](Self::areas) it's given. Else GPUI sees the
    /// presses there, and the host is asked for what they do (below).
    fn takes_areas(&self) -> bool {
        false
    }
    /// The pointer is dragging a bar.
    fn start_move(&self, _window: &mut Window) {}
    /// A bar was double-clicked.
    fn double_click(&self, _window: &mut Window) {}
    /// A bar was right-clicked.
    fn menu(&self, _at: Point<Pixels>, _window: &mut Window) {}
    /// Whether it can open another window ([`open`](Self::open)).
    fn opens(&self) -> bool {
        false
    }
    /// Opens another window on page `at` of the board (a path).
    fn open(&self, _at: &str) {}
}

struct Host(Rc<dyn WindowHost>);

impl gpui::Global for Host {}

/// Sets the platform's host (at start).
pub fn set_host(cx: &mut App, host: Rc<dyn WindowHost>) {
    cx.set_global(Host(host));
}

fn host(window: &Window, cx: &App) -> Option<Rc<dyn WindowHost>> {
    cx.try_global::<Host>()
        .map(|h| h.0.clone())
        .filter(|h| h.on(window))
}

/// What opens another window on a page of the board (by its path); none where the platform has no more windows (a
/// browser, whose tabs do).
pub fn opener(cx: &App) -> Option<impl Fn(&str) + 'static> {
    let host = cx.try_global::<Host>()?.0.clone();
    host.opens().then_some(move |at: &str| host.open(at))
}

/// What the window's buttons take of the top of the page (nothing in a browser).
pub fn overlay(window: &Window, cx: &App) -> Overlay {
    host(window, cx).map_or(Overlay::default(), |h| h.overlay(window))
}

/// `top`, or the title bar's height where that's more (`max(<top>, env(titlebar-area-height, 0px))`): for what covers
/// the whole window but a margin, which keeps clear of the window's buttons.
pub fn below_buttons(top: f32, window: &Window, cx: &App) -> f32 {
    top.max(overlay(window, cx).height)
}

/// A part of the window, in the order they're drawn: a later one is over an earlier one.
enum Part {
    /// A bar that moves the window.
    Bar(Hitbox),
    /// What doesn't: a control on a bar, a backdrop. With how many nodes huntaway-a11y had recorded before it.
    NoDrag(Bounds<Pixels>, usize),
}

/// The nodes huntaway-a11y has recorded of the frame so far.
fn recorded() -> usize {
    huntaway_a11y::with_tree(|t| t.nodes.len())
}

impl Part {
    fn bounds(&self) -> Bounds<Pixels> {
        match self {
            Part::Bar(h) => h.bounds.intersect(&h.content_mask.bounds),
            Part::NoDrag(b, _) => *b,
        }
    }
}

type Parts = Rc<RefCell<Vec<Part>>>;

thread_local! {
    /// The parts of the frame being laid out ([`surface`] starts one).
    static PARTS: RefCell<Parts> = RefCell::default();
    /// Whether the left button went down on a bar, and hasn't come up or moved the window since.
    static PRESSED: Cell<bool> = const { Cell::new(false) };
}

fn add(part: Part) {
    PARTS.with(|p| p.borrow().borrow_mut().push(part));
}

/// Whether the window can be moved by `at`, by the parts' order.
fn movable(parts: &[(Bounds<Pixels>, bool)], at: Point<Pixels>) -> bool {
    parts
        .iter()
        .rev()
        .find(|(b, _)| b.contains(&at))
        .is_some_and(|(_, bar)| *bar)
}

/// `from` without `cut`: up to four boxes (above, below, left and right of it).
fn without(from: Bounds<Pixels>, cut: &Bounds<Pixels>, out: &mut Vec<Bounds<Pixels>>) {
    let c = from.intersect(cut);
    if c.size.width <= px(0.) || c.size.height <= px(0.) {
        out.push(from);
        return;
    }
    let mut add = |x: Pixels, y: Pixels, right: Pixels, bottom: Pixels| {
        if right > x && bottom > y {
            out.push(Bounds::new(point(x, y), size(right - x, bottom - y)));
        }
    };
    add(from.left(), from.top(), from.right(), c.top());
    add(from.left(), c.top(), c.left(), c.bottom());
    add(c.right(), c.top(), from.right(), c.bottom());
    add(from.left(), c.bottom(), from.right(), from.bottom());
}

/// The boxes of the parts' bars that nothing drawn after them takes, none overlapping another.
fn areas(parts: &[(Bounds<Pixels>, bool)]) -> Vec<Bounds<Pixels>> {
    let mut free: Vec<Bounds<Pixels>> = Vec::new();
    for (bounds, bar) in parts {
        let mut next = Vec::with_capacity(free.len() + 1);
        for f in free {
            without(f, bounds, &mut next);
        }
        if *bar && bounds.size.width > px(0.) && bounds.size.height > px(0.) {
            next.push(*bounds);
        }
        free = next;
    }
    free
}

/// How finely a bar is looked at for what occludes it (a dialog's backdrop, a menu over its end): in columns this wide,
/// each left out where anything is over it.
const COLUMN: f32 = 24.;

/// The columns of `bar` that something occludes in the last frame.
fn covered(bar: &Hitbox, window: &Window) -> Vec<Bounds<Pixels>> {
    let b = bar.bounds.intersect(&bar.content_mask.bounds);
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    if w <= 0. || h <= 0. {
        return vec![];
    }
    let n = (w / COLUMN).ceil() as usize;
    (0..n)
        .filter_map(|i| {
            let x = i as f32 * COLUMN;
            let cw = COLUMN.min(w - x);
            let free = [0.15, 0.5, 0.85]
                .iter()
                .all(|y| bar.is_hovered_at(b.origin + point(px(x + cw / 2.), px(h * y)), window));
            (!free)
                .then(|| Bounds::new(b.origin + point(px(x), px(0.)), size(px(cw), b.size.height)))
        })
        .collect()
}

/// Starts a window's frame: the first child of the window's root, before anything with a bar in it.
pub fn surface() -> Surface {
    Surface
}

/// [`surface`]'s element.
pub struct Surface;

/// A frame [`surface`] started: its window's host and the parts laid out in it.
pub struct Started {
    host: Rc<dyn WindowHost>,
    parts: Parts,
}

/// [`bar`]'s and [`no_drag`]'s element: lays out as nothing over its parent.
pub struct Cover {
    bar: bool,
}

/// [`space`]'s element.
pub struct Space {
    side: Side,
    padding: f32,
    margin_y: f32,
    gap: f32,
}

/// Makes its parent a bar that moves the window (`.drag`), but for the controls on it. Its parent's last child: the
/// controls are the ones laid out before it.
pub fn bar() -> Cover {
    Cover { bar: true }
}

/// Its parent doesn't move the window though it's on a bar or over one (`.no-drag`, `.fixed`): what takes clicks and
/// isn't a control huntaway-a11y knows, and doesn't occlude what's under it. The first child of a page drawn over
/// another with a bar of its own, too: what's marked on the one behind is then not taken to be on its.
pub fn no_drag() -> Cover {
    Cover { bar: false }
}

/// Room for the window's buttons, at the `side` end of a top bar (a flex row). `padding` takes back the bar's own on
/// that side (20 in a `px-5` bar), so that its gap is all there is between the bar's content and them.
pub fn space(side: Side, padding: f32) -> Space {
    Space {
        side,
        padding,
        margin_y: 0.,
        gap: 0.,
    }
}

impl Space {
    /// Takes back the bar's padding above and below too (`-my-2` in a `py-2` bar).
    pub fn margin_y(mut self, padding: f32) -> Self {
        self.margin_y = padding;
        self
    }
    /// The room between the bar's content and the buttons, in a bar with no gap of its own (`ml-3`).
    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }
}

/// The end of a page's top bar, whose padding is `padding`: it moves the window, with room for the window's buttons
/// on the right. `header.children(window_controls::bar_end(20.))`, after its last child.
pub fn bar_end(padding: f32) -> [AnyElement; 2] {
    [
        bar().into_any_element(),
        space(Side::Right, padding).into_any_element(),
    ]
}

/// A strip over the top of a page with no top bar of its own (`DragStrip`: the token screen, the onboarding), which
/// moves the window. The last child of the page's box.
pub fn strip() -> gpui::Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(TOP_BAR))
        .child(bar())
}

/// Whether `node` is a control, which keeps its clicks on a bar: `button, a, input, select, textarea, label, summary,
/// [role="button"], [contenteditable], [tabindex]`.
fn is_control(node: &huntaway_a11y::Node) -> bool {
    use Role::*;
    matches!(
        node.role,
        Button
            | Link
            | TextBox
            | TextArea
            | FileInput
            | ColorInput
            | Checkbox
            | Switch
            | Radio
            | ComboBox
            | Tab
            | Label
            | MenuItem
            | MenuItemCheckbox
            | MenuItemRadio
            | Option
    ) || node
        .attrs
        .iter()
        .any(|(k, _)| matches!(k.as_ref(), "tabindex" | "contenteditable"))
}

/// Whether `b` is on `bar` (to a pixel; what overflows its end is too).
fn inside(b: &Bounds<Pixels>, bar: &Bounds<Pixels>) -> bool {
    let slack = px(1.);
    b.left() >= bar.left() - slack
        && b.top() >= bar.top() - slack
        && b.bottom() <= bar.bottom() + slack
}

/// The controls on `bar`, of the frame's nodes so far: the last ones, back to the first that isn't on it (what the bar
/// is in, or what comes before it). What's behind a bar drawn over another page isn't on it.
fn controls(nodes: &[Placed], bar: &Bounds<Pixels>) -> Vec<Bounds<Pixels>> {
    nodes
        .iter()
        .rev()
        .take_while(|n| inside(&n.bounds, bar))
        .filter(|n| is_control(&n.node))
        .map(|n| n.clip)
        .collect()
}

/// An element that lays out as nothing: over its parent (`inset-0`), or nowhere.
fn absolute(over_parent: bool) -> Style {
    let mut style = Style {
        position: gpui::Position::Absolute,
        ..Default::default()
    };
    if over_parent {
        style.inset = gpui::Edges::all(px(0.).into());
    }
    style
}

impl Element for Cover {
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
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (window.request_layout(absolute(true), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if host(window, cx).is_none() {
            return;
        }
        if !self.bar {
            add(Part::NoDrag(
                bounds.intersect(&window.content_mask().bounds),
                recorded(),
            ));
            return;
        }
        // What's marked `no_drag` on the bar was laid out before it, as its controls were, so it's put back after it.
        // What's before the last that isn't on it is another page's.
        let (mut on, mut since) = (Vec::new(), 0);
        PARTS.with(|p| {
            for part in p.borrow().borrow().iter().rev() {
                match part {
                    Part::NoDrag(b, _) if inside(b, &bounds) => on.push(*b),
                    Part::NoDrag(_, recorded) => {
                        since = *recorded;
                        break;
                    }
                    Part::Bar(_) => break,
                }
            }
        });
        add(Part::Bar(
            window.insert_hitbox(bounds, HitboxBehavior::Normal),
        ));
        on.extend(huntaway_a11y::with_tree(|t| {
            controls(t.nodes.get(since..).unwrap_or_default(), &bounds)
        }));
        for b in on {
            add(Part::NoDrag(b, recorded()));
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}

impl Element for Space {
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
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let overlay = overlay(window, cx);
        let width = match self.side {
            Side::Left => overlay.left,
            Side::Right => overlay.right,
        };
        // Out of the row where there are no buttons, so it takes no gap either.
        let mut style = absolute(false);
        if width > 0. {
            style.position = gpui::Position::Relative;
            style.flex_shrink = 0.;
            style.align_self = Some(gpui::AlignItems::Stretch);
            style.size.width = px(width).into();
            let (left, right) = match self.side {
                Side::Left => (-self.padding, self.gap),
                Side::Right => (self.gap, -self.padding),
            };
            style.margin = gpui::Edges {
                top: px(-self.margin_y).into(),
                bottom: px(-self.margin_y).into(),
                left: px(left).into(),
                right: px(right).into(),
            };
        }
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}

impl Element for Surface {
    type RequestLayoutState = ();
    type PrepaintState = Option<Started>;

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
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (window.request_layout(absolute(false), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let host = host(window, cx)?;
        let parts = Parts::default();
        PARTS.with(|p| *p.borrow_mut() = parts.clone());
        Some(Started { host, parts })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        frame: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(Started { host, parts }) = frame.take() else {
            return;
        };
        if host.takes_areas() {
            // Once the frame is drawn: what's over a bar is in its hit test then.
            window.defer(cx, move |window, _| {
                host.areas(areas(&flat(&parts.borrow(), |bar| covered(bar, window))));
            });
            return;
        }
        // The window's first listeners, so the last to see a press as it bubbles: what a control stopped isn't one on
        // its bar.
        let over = {
            let parts = parts.clone();
            move |at: Point<Pixels>, window: &Window| {
                let parts = parts.borrow();
                movable(&flat(&parts, |_| vec![]), at)
                    && parts.iter().any(|p| {
                        matches!(p, Part::Bar(h) if p.bounds().contains(&at) && h.is_hovered_at(at, window))
                    })
            }
        };
        let h = host.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, _| {
            if phase != DispatchPhase::Bubble {
                // Whatever takes the press, an earlier one is over.
                PRESSED.set(false);
                return;
            }
            match e.button {
                MouseButton::Left if over(e.position, window) => {
                    if e.click_count == 2 {
                        h.double_click(window);
                    } else {
                        PRESSED.set(true);
                    }
                }
                MouseButton::Right if over(e.position, window) => h.menu(e.position, window),
                _ => {}
            }
        });
        // It moves once the pointer does: a click on a bar, and a double click, stay the page's.
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
            if phase != DispatchPhase::Capture || !PRESSED.get() {
                return;
            }
            PRESSED.set(false);
            if e.pressed_button == Some(MouseButton::Left) {
                host.start_move(window);
            }
        });
        window.on_mouse_event(|_: &MouseUpEvent, _, _, _| PRESSED.set(false));
    }
}

/// The parts' boxes, each whether it's a bar, with what `covered` says of each bar after it.
fn flat(
    parts: &[Part],
    covered: impl Fn(&Hitbox) -> Vec<Bounds<Pixels>>,
) -> Vec<(Bounds<Pixels>, bool)> {
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        out.push((part.bounds(), matches!(part, Part::Bar(_))));
        if let Part::Bar(h) = part {
            out.extend(covered(h).into_iter().map(|b| (b, false)));
        }
    }
    out
}

#[cfg(test)]
mod tests;
