//! The text an element draws made selectable: where it was drawn ([`Shape`]), its elements ([`Area`]), and the mouse on
//! it ([`follow_mouse`]).

use super::*;
use crate::inline::Placed;

/// Where a block was drawn, for finding the place under the mouse and showing what's selected.
#[derive(Clone)]
pub enum Shape {
    /// Laid out by [`crate::inline`].
    Inline(Placed),
    /// GPUI's own text, of `len` bytes. `tabs`: the block's own text where its tabs are drawn as spaces (to stops of 4).
    Styled {
        layout: TextLayout,
        len: usize,
        tabs: Option<SharedString>,
    },
}

/// Each row of a GPUI text: its top, the bytes of the text on it and the x its first is at on its unwrapped line.
fn rows(layout: &TextLayout) -> Vec<(Pixels, Range<usize>, Pixels, usize, bool)> {
    let mut out = vec![];
    let (mut y, mut start) = (layout.bounds().top(), 0);
    for (n, line) in layout.line_layouts().iter().enumerate() {
        // Glyphs of text that runs right to left go back through it; rows don't.
        let cuts: Vec<usize> = line
            .wrap_boundaries()
            .iter()
            .map(|b| line.runs()[b.run_ix].glyphs[b.glyph_ix].index)
            .scan(0, |last, i| {
                *last = i.max(*last);
                Some(*last)
            })
            .collect();
        for i in 0..=cuts.len() {
            let from = if i == 0 { 0 } else { cuts[i - 1] };
            let to = cuts.get(i).copied().unwrap_or(line.len());
            let x = line.unwrapped_layout.x_for_index(from);
            out.push((y, start + from..start + to, x, n, i == cuts.len()));
            y += layout.line_height();
        }
        start += line.len() + 1;
    }
    out
}

/// The byte of a text with tabs at byte `shown` of it drawn with spaces for them.
fn source_index(source: &str, shown: usize) -> usize {
    let (mut col, mut at) = (0, 0);
    for (i, c) in source.char_indices() {
        let (cols, bytes) = if c == '\t' {
            (4 - col % 4, 4 - col % 4)
        } else {
            (1, c.len_utf8())
        };
        // Past a tab's middle is after it.
        if at + bytes.div_ceil(2) > shown || at >= shown {
            return i;
        }
        col = if c == '\n' { 0 } else { col + cols };
        at += bytes;
    }
    source.len()
}

/// [`source_index`]'s other way.
fn shown_index(source: &str, index: usize) -> usize {
    let (mut col, mut at) = (0, 0);
    for c in source[..floor(source, index)].chars() {
        let (cols, bytes) = if c == '\t' {
            (4 - col % 4, 4 - col % 4)
        } else {
            (1, c.len_utf8())
        };
        col = if c == '\n' { 0 } else { col + cols };
        at += bytes;
    }
    // Past its end: its line break, selected too.
    at + index.saturating_sub(source.len())
}

impl Shape {
    pub fn bounds(&self) -> Bounds<Pixels> {
        match self {
            Shape::Inline(p) => p.bounds,
            Shape::Styled { layout, .. } => layout.bounds(),
        }
    }

    /// The place in the text nearest `p`.
    pub fn index_at(&self, p: Point<Pixels>) -> usize {
        match self {
            Shape::Inline(placed) => placed.index_at(p),
            Shape::Styled { layout, len, tabs } => {
                let b = layout.bounds();
                let rows = rows(layout);
                if p.y < b.top() {
                    return 0;
                }
                let Some((_, range, x0, n, _)) = rows
                    .iter()
                    .find(|(y, ..)| p.y < *y + layout.line_height())
                    .or(rows.last())
                else {
                    return 0;
                };
                let lines = layout.line_layouts();
                let before: usize = lines[..*n].iter().map(|l| l.len() + 1).sum();
                let x = (p.x - b.left()).max(px(0.)) + *x0;
                let at = before + lines[*n].unwrapped_layout.closest_index_for_x(x);
                let at = at.clamp(range.start, range.end);
                match tabs {
                    Some(source) => source_index(source, at),
                    // An empty line is drawn as a space.
                    None => at.min(*len),
                }
            }
        }
    }

    /// Paints `range` of GPUI's own text as selected, under it.
    fn paint_selected(&self, range: &Range<usize>, window: &mut Window) {
        let Shape::Styled { layout, tabs, .. } = self else {
            return;
        };
        let range = match tabs {
            Some(s) => shown_index(s, range.start)..shown_index(s, range.end),
            None => range.clone(),
        };
        let lines = layout.line_layouts();
        let left = layout.bounds().left();
        for (y, row, x0, n, last) in rows(layout) {
            let (s, e) = (range.start.max(row.start), range.end.min(row.end));
            let through = last && range.start <= row.end && range.end > row.end;
            if s > e || (s == e && !through) {
                continue;
            }
            let before: usize = lines[..n].iter().map(|l| l.len() + 1).sum();
            let x = |i: usize| lines[n].unwrapped_layout.x_for_index(i - before) - x0;
            let (from, mut to) = (x(s), x(e));
            if through {
                to += layout.line_height() / 4.;
            }
            let b = Bounds::new(point(left + from, y), size(to - from, layout.line_height()));
            window.paint_quad(fill(b, crate::style::selection()));
        }
    }
}

/// The place nearest `p` in the blocks drawn: the nearest by height, then sideways (a table row's cells).
pub fn pos_at<'a>(
    shapes: impl Iterator<Item = (usize, Bounds<Pixels>, &'a Shape)>,
    p: Point<Pixels>,
) -> Option<Pos> {
    let (_, block, shape) = shapes
        .map(|(block, b, shape)| (away(p, b), block, shape))
        .min_by(|a, b| a.0.total_cmp(&b.0))?;
    Some(Pos {
        block,
        offset: shape.index_at(p),
    })
}

/// How far `p` is from `b`, its height counting before its side.
pub(crate) fn away(p: Point<Pixels>, b: Bounds<Pixels>) -> f32 {
    let off = |v: Pixels, lo: Pixels, hi: Pixels| {
        if v < lo {
            (lo - v).as_f32()
        } else if v > hi {
            (v - hi).as_f32()
        } else {
            0.
        }
    };
    off(p.y, b.top(), b.bottom()) * 10_000. + off(p.x, b.left(), b.right())
}

/// Called with the place clicked (nothing selected).
pub type OnClick = Rc<dyn Fn(Pos, &MouseUpEvent, &mut Window, &mut App)>;

/// A text that can be selected: see the module.
#[derive(Clone)]
pub struct Area {
    id: SharedString,
    lines: Rc<dyn Lines>,
    /// The blocks drawn this frame.
    placed: Rc<RefCell<Vec<(usize, Shape)>>>,
    on_click: Option<OnClick>,
    scroller: bool,
}

impl Area {
    /// `id`: its own in the page, the same each frame.
    pub fn new(id: impl Into<SharedString>, lines: Rc<dyn Lines>) -> Area {
        Area {
            id: id.into(),
            lines,
            placed: Rc::default(),
            on_click: None,
            scroller: false,
        }
    }

    /// Called as its text is clicked, when that selects nothing.
    pub fn on_click(
        mut self,
        f: impl Fn(Pos, &MouseUpEvent, &mut Window, &mut App) + 'static,
    ) -> Area {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// It's round what scrolls it (a virtual list), not inside it: a drag past its own edge scrolls it.
    pub fn scroller(mut self) -> Area {
        self.scroller = true;
        self
    }

    /// Block `block` was drawn as `shape`: from its element's paint.
    pub fn place(&self, block: usize, shape: Shape) {
        self.placed.borrow_mut().push((block, shape));
    }

    /// Which bytes of block `block`, `len` long, are selected.
    pub fn selected(&self, block: usize, len: usize) -> Option<Range<usize>> {
        of_block(range_in(&self.id)?, block, len)
    }

    /// Block `block` drawn as `text` (with its tabs as spaces: [`untabbed`]), and a text node of it.
    pub fn line(&self, block: usize, text: StyledText) -> Line {
        let source = self.lines.text(block);
        Line {
            area: self.clone(),
            block,
            len: source.len(),
            tabs: source.contains('\t').then(|| source.into_owned().into()),
            silent: false,
            layout: text.layout().clone(),
            text,
        }
    }

    /// Round the element its blocks are drawn in.
    pub fn wrap(&self, child: impl IntoElement) -> Selectable {
        Selectable {
            area: self.clone(),
            child: Some(child.into_any_element()),
        }
    }

    fn pos_at(&self, p: Point<Pixels>) -> Option<Pos> {
        let placed = self.placed.borrow();
        pos_at(placed.iter().map(|(i, s)| (*i, s.bounds(), s)), p)
    }

    /// Whether `p` is beside one of its blocks, not between them over something else (a form under a line).
    fn beside(&self, p: Point<Pixels>) -> bool {
        self.placed.borrow().iter().any(|(_, s)| {
            let b = s.bounds();
            p.y >= b.top() && p.y < b.bottom()
        })
    }
}

/// [`Area::line`]'s element: GPUI's text, what's selected of it shown.
pub struct Line {
    area: Area,
    block: usize,
    len: usize,
    tabs: Option<SharedString>,
    silent: bool,
    layout: TextLayout,
    text: StyledText,
}

/// `text` with its tabs as spaces, to stops of 4 (Tailwind's `tab-size`), as a [`Line`] of it is drawn.
pub fn untabbed(text: &str) -> Cow<'_, str> {
    if !text.contains('\t') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut col = 0;
    for c in text.chars() {
        let cols = if c == '\t' { 4 - col % 4 } else { 1 };
        if c == '\t' {
            out.extend(std::iter::repeat_n(' ', cols));
        } else {
            out.push(c);
        }
        col = if c == '\n' { 0 } else { col + cols };
    }
    Cow::Owned(out)
}

impl Line {
    /// With no text node of its own: what it's in has one.
    pub fn silent(mut self) -> Line {
        self.silent = true;
        self
    }
}

impl Element for Line {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let (layout, ()) = self.text.request_layout(id, inspector_id, window, cx);
        (layout, ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        self.text
            .prepaint(id, inspector_id, bounds, &mut (), window, cx);
        if !self.silent && huntaway_a11y::enabled() {
            let text = self.area.lines.text(self.block).into_owned();
            huntaway_a11y::leaf(huntaway_a11y::text_node(text), bounds, window);
        }
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.set_cursor_style(CursorStyle::IBeam, hitbox);
        let shape = Shape::Styled {
            layout: self.layout.clone(),
            len: self.len,
            tabs: self.tabs.clone(),
        };
        if let Some(range) = self.area.selected(self.block, self.len) {
            shape.paint_selected(&range, window);
        }
        self.area.place(self.block, shape);
        self.text
            .paint(id, inspector_id, bounds, &mut (), &mut (), window, cx);
    }
}

/// [`Area::wrap`]'s element.
pub struct Selectable {
    area: Area,
    child: Option<AnyElement>,
}

impl Element for Selectable {
    type RequestLayoutState = AnyElement;
    type PrepaintState = Hitbox;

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
    ) -> (LayoutId, AnyElement) {
        let mut child = self.child.take().expect("laid out once");
        (child.request_layout(window, cx), child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        child.prepaint(window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.area.placed.borrow_mut().clear();
        if range_in(&self.area.id).is_some() {
            set_lines(&self.area.id, self.area.lines.clone());
        }
        let pressed = {
            let (area, hitbox) = (self.area.clone(), hitbox.clone());
            move |e: &MouseDownEvent, window: &mut Window, _: &mut App| {
                if !hitbox.is_hovered_at(e.position, window)
                    || window.default_prevented()
                    || pressing()
                    || !area.beside(e.position)
                {
                    return false;
                }
                let Some(pos) = area.pos_at(e.position) else {
                    return false;
                };
                press(&area.id, area.lines.clone(), pos, e, window);
                true
            }
        };
        let find = {
            let area = self.area.clone();
            move |p| area.pos_at(p)
        };
        let released = {
            let area = self.area.clone();
            move |e: &MouseUpEvent, selected: bool, window: &mut Window, cx: &mut App| {
                if let (false, Some(f), Some(pos)) =
                    (selected, &area.on_click, area.pos_at(e.position))
                {
                    f(pos, e, window, cx)
                }
            }
        };
        follow_mouse(
            Mouse {
                area: self.area.id.clone(),
                bounds,
                scroller: self.area.scroller,
            },
            pressed,
            find,
            released,
            window,
        );
        // After its own handlers: a press on what's in it is that's first (a button, a text of its own).
        child.paint(window, cx);
    }
}

/// What [`follow_mouse`] is for: the area, where it's drawn, and whether it's what scrolls itself.
pub struct Mouse {
    pub area: SharedString,
    pub bounds: Bounds<Pixels>,
    pub scroller: bool,
}

/// Follows the mouse for an area as it's painted: `press` starts a selection where the button went down, if it's on the
/// area's text (else one it has is dropped, as by a press anywhere else); it goes on to the place `find` finds under
/// the mouse, wherever that goes; and `click` is called when the button comes up where it went down, with whether
/// that selected too (a double-click's word). Past the edge of what it's scrolled in, the mouse scrolls it.
pub fn follow_mouse(
    mouse: Mouse,
    press: impl Fn(&MouseDownEvent, &mut Window, &mut App) -> bool + 'static,
    find: impl Fn(Point<Pixels>) -> Option<Pos> + Clone + 'static,
    click: impl Fn(&MouseUpEvent, bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
) {
    let Mouse {
        area,
        bounds,
        scroller,
    } = mouse;
    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
        if e.button != MouseButton::Left {
            return;
        }
        match phase {
            // Before any other: the page's selection goes with a press anywhere, unless Shift takes it on.
            DispatchPhase::Capture => {
                if !e.modifiers.shift && clear_any() {
                    window.refresh();
                }
            }
            DispatchPhase::Bubble => {
                if press(e, window, cx) {
                    leave_field(window, cx);
                }
            }
        }
    });
    let (id, at) = (area.clone(), find.clone());
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
        if phase != DispatchPhase::Bubble || !dragging(&id) {
            return;
        }
        if e.pressed_button == Some(MouseButton::Left) {
            drag(&id, e.position, at(e.position), window);
        } else {
            // Let go where the window couldn't see it.
            release(&id, e.position);
        }
    });
    let id = area.clone();
    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || e.button != MouseButton::Left {
            return;
        }
        let released = release(&id, e.position);
        if released != Released::Drag {
            click(
                e,
                released == Released::Selecting || e.click_count > 1,
                window,
                cx,
            );
            window.refresh();
        }
    });
    if dragging(&area) {
        scroll_past_edge(area, bounds, scroller, find, window);
    }
}

/// A press on text takes the keys from the field or terminal that had them, as a page's does (one that has a focus of
/// its own for them, a thread, takes them next).
fn leave_field(window: &mut Window, cx: &mut App) {
    let in_field = window.context_stack().iter().any(|c| {
        ["TextInput", "CodeEditor", "Terminal"]
            .iter()
            .any(|f| c.contains(f))
    });
    if in_field {
        window.blur(cx);
    }
}

/// While the mouse is held past the edge of the box the area is scrolled in, that scrolls towards it, a step a frame,
/// and the selection goes on with it, as a browser does.
fn scroll_past_edge(
    area: SharedString,
    bounds: Bounds<Pixels>,
    scroller: bool,
    find: impl Fn(Point<Pixels>) -> Option<Pos> + 'static,
    window: &mut Window,
) {
    let mask = window.content_mask().bounds;
    let seen = if scroller {
        mask.intersect(&bounds)
    } else {
        mask
    };
    // Nothing of it to scroll over.
    if seen.size.width < px(2.) || seen.size.height < px(2.) {
        return;
    }
    let Some(at) = CURRENT.with(|c| c.borrow().as_ref().map(|c| c.at)) else {
        return;
    };
    // How far past each edge it is, where the area goes on past it too.
    let past = |p: Pixels, lo: Pixels, hi: Pixels, from: Pixels, to: Pixels| {
        if p < lo && (scroller || from < lo) {
            p - lo
        } else if p > hi && (scroller || to > hi) {
            p - hi
        } else {
            px(0.)
        }
    };
    let by = point(
        past(
            at.x,
            seen.left(),
            seen.right(),
            bounds.left(),
            bounds.right(),
        ),
        past(
            at.y,
            seen.top(),
            seen.bottom(),
            bounds.top(),
            bounds.bottom(),
        ),
    );
    if by == Point::default() || SCROLLING.replace(true) {
        return;
    }
    let step = |v: Pixels| {
        if v == px(0.) {
            v
        } else {
            px(-v.as_f32().signum() * v.as_f32().abs().clamp(4., 30.))
        }
    };
    let delta = point(step(by.x), step(by.y));
    let inside = point(
        at.x.clamp(seen.left() + px(1.), seen.right() - px(1.)),
        at.y.clamp(seen.top() + px(1.), seen.bottom() - px(1.)),
    );
    window.on_next_frame(move |window, cx| {
        SCROLLING.set(false);
        if !dragging(&area) {
            return;
        }
        window.dispatch_event(
            PlatformInput::Scroll(ScrollEvent {
                position: inside,
                delta: ScrollDelta::Pixels(delta),
                ..Default::default()
            }),
            cx,
        );
        drag(&area, at, find(at), window);
        window.refresh();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_drawn_as_spaces_are_still_one_character() {
        let t = "\ta\tb";
        assert_eq!(untabbed(t), "    a   b");
        // Drawn: four spaces, `a`, three spaces, `b`.
        let shown: Vec<usize> = (0..=t.len()).map(|i| shown_index(t, i)).collect();
        assert_eq!(shown, [0, 4, 5, 8, 9]);
        for (i, at) in shown.iter().enumerate() {
            assert_eq!(source_index(t, *at), i, "at {at}");
        }
        assert_eq!(source_index(t, 1), 0);
        assert_eq!(source_index(t, 3), 1);
    }
}
