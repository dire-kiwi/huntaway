//! Block layout, as a browser's for the few kinds of box Markdown makes: boxes with margins, padding, borders and
//! backgrounds stacked down the page with CSS's collapsing margins, paragraphs (inline.rs), list markers, and tables
//! laid out as `table-layout: auto` does when the table is wider than its content. One element lays out and paints
//! the whole document at fractional positions, as the browser does: GPUI's own layout rounds every length and
//! measured size to device pixels, which drifts a long document by pixels from the page it copies.

use std::cell::{self, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ContentMask, Corners, CursorStyle, DispatchPhase, Edges, Element, ElementId,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId, Pixels, Point,
    ScrollEvent, Style, Window, fill, point, px, size,
};

use crate::inline::{self, Geometry, Paragraph, Placed};

/// A list item's marker, drawn before its first line.
#[derive(Debug, Clone)]
pub enum Marker {
    /// A bullet: a disc of `diameter` in `color`, its centre `dx` before the item's box and `dy` above its first
    /// line's baseline.
    Disc {
        diameter: f32,
        dx: f32,
        dy: f32,
        color: Hsla,
    },
    /// A number (`3.`), ending `gap` before the item's box.
    Number { para: Rc<Paragraph>, gap: f32 },
}

#[derive(Debug, Clone, Default)]
pub struct BoxStyle {
    /// Top, right, bottom, left.
    pub padding: [f32; 4],
    pub border: [f32; 4],
    pub border_color: Option<Hsla>,
    pub radius: f32,
    pub background: Option<Hsla>,
    /// Content that doesn't fit is cut off at the padding's edge, and scrolls sideways (`overflow-x: auto`: code too
    /// wide for its box) by this much.
    pub clip: bool,
    pub scroll_x: Rc<cell::Cell<f32>>,
}

#[derive(Debug, Clone)]
pub enum Node {
    Box {
        margin: (f32, f32),
        style: BoxStyle,
        marker: Option<Marker>,
        children: Vec<Node>,
    },
    /// A paragraph; `index` is its place in the document's selectable text.
    Text {
        margin: (f32, f32),
        para: Rc<Paragraph>,
        index: usize,
        /// Laid out on one line per hard break however wide (code).
        nowrap: bool,
        /// What it is to the accessibility tree.
        role: TextRole,
    },
    Table {
        margin: (f32, f32),
        rows: Vec<Row>,
    },
}

/// What a paragraph of the document is, as the React page's element: a `<p>`, a heading, a code block's `<pre>`.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum TextRole {
    #[default]
    Paragraph,
    Heading(u8),
    /// A code block, in its fence's language.
    Code(Option<String>),
}

/// A passage marked in the text (a guide's passage asked about): its block, its bytes, its colour, and the name of the
/// page's CSS highlight it is in the accessibility mirror (`guide-asked`).
#[derive(Clone, Debug, PartialEq)]
pub struct PassageMark {
    pub block: usize,
    pub range: Range<usize>,
    pub color: Hsla,
    pub name: gpui::SharedString,
}

/// [`Document::on_select`].
pub type OnA11ySelect = Rc<dyn Fn(usize, Range<usize>, &mut Window, &mut App)>;

/// The attributes each link's element has on the React page (`href`, `target`…), by the link's index.
pub type LinkAttrs = Rc<Vec<Vec<(gpui::SharedString, gpui::SharedString)>>>;

#[derive(Debug, Clone)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub padding: (f32, f32),
    /// The border under it (none under the last row).
    pub border: Option<Hsla>,
}

#[derive(Debug, Clone)]
pub struct Cell {
    pub text: Option<(Rc<Paragraph>, usize)>,
    /// Left and right padding.
    pub padding: (f32, f32),
}

impl Node {
    pub fn margin(&self) -> (f32, f32) {
        match self {
            Node::Box { margin, .. } | Node::Text { margin, .. } | Node::Table { margin, .. } => {
                *margin
            }
        }
    }

    pub fn set_margin(&mut self, m: (f32, f32)) {
        match self {
            Node::Box { margin, .. } | Node::Text { margin, .. } | Node::Table { margin, .. } => {
                *margin = m
            }
        }
    }
}

/// A node laid out: its size, the margins it shows its neighbours (its own and those collapsing through it), and where
/// its parts are, relative to its border box.
#[derive(Debug, Clone)]
pub struct Laid {
    pub width: f32,
    pub height: f32,
    pub mt: f32,
    pub mb: f32,
    pub kind: LaidKind,
}

#[derive(Debug, Clone)]
pub enum LaidKind {
    Box {
        /// Each child's offset in the box, and its layout.
        children: Vec<(Point<f32>, Laid)>,
        marker: Option<(Marker, f32)>,
    },
    Text(Rc<inline::Layout>),
    Table {
        rows: Vec<LaidRow>,
    },
}

/// A table's row laid out: its top and height, and its cells.
#[derive(Debug, Clone)]
pub struct LaidRow {
    pub top: f32,
    pub height: f32,
    pub cells: Vec<LaidCell>,
}

/// A table cell laid out: its x and width, and its text's layout.
#[derive(Debug, Clone)]
pub struct LaidCell {
    pub x: f32,
    pub width: f32,
    pub text: Option<Rc<inline::Layout>>,
}

/// A length as Chromium keeps it: in 64ths of a pixel, rounded down (a 22.4px line is 22.390625px). Over a long
/// document the difference adds up to pixels.
pub(crate) fn lu(v: f32) -> f32 {
    (v * 64.).floor() / 64.
}

/// Lays `node` out in `width`.
pub fn layout(node: &Node, width: f32, window: &Window) -> Laid {
    let (mt, mb) = node.margin();
    let margin = &(lu(mt), lu(mb));
    match node {
        Node::Text { para, nowrap, .. } => {
            let l = Rc::new(inline::layout(para, (!nowrap).then_some(width), window));
            Laid {
                width: if *nowrap {
                    l.content_width.max(width)
                } else {
                    width
                },
                height: l.height,
                mt: margin.0,
                mb: margin.1,
                kind: LaidKind::Text(l),
            }
        }
        Node::Box {
            style,
            marker,
            children,
            ..
        } => {
            let [pt, pr, pb, pl] = style.padding.map(lu);
            let [bt, br, bb, bl] = style.border;
            let inner = (width - pl - pr - bl - br).max(0.);
            let kids: Vec<Laid> = children.iter().map(|c| layout(c, inner, window)).collect();
            let through_top = pt == 0. && bt == 0.;
            let through_bottom = pb == 0. && bb == 0.;
            let mut y = bt + pt;
            let mut placed = Vec::with_capacity(kids.len());
            let mut prev_mb: Option<f32> = None;
            for k in &kids {
                y += match prev_mb {
                    None if through_top => 0.,
                    None => k.mt,
                    Some(p) => p.max(k.mt),
                };
                prev_mb = Some(k.mb);
                placed.push(point(bl + pl, y));
                y += k.height;
            }
            if let Some(last) = kids.last()
                && !through_bottom
            {
                y += last.mb;
            }
            y += pb + bb;
            let mt = match kids.first() {
                Some(first) if through_top => margin.0.max(first.mt),
                _ => margin.0,
            };
            let mb = match kids.last() {
                Some(last) if through_bottom => margin.1.max(last.mb),
                _ => margin.1,
            };
            // The marker sits on the first line's baseline.
            let marker = marker.clone().map(|m| {
                let baseline = placed
                    .first()
                    .zip(kids.first())
                    .and_then(|(at, k)| first_baseline(k).map(|b| at.y + b))
                    .unwrap_or(16.05);
                (m, baseline)
            });
            Laid {
                width,
                height: y,
                mt,
                mb,
                kind: LaidKind::Box {
                    children: placed.into_iter().zip(kids).collect(),
                    marker,
                },
            }
        }
        Node::Table { rows, .. } => {
            let cols = rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
            // Each column's widest content with its padding; the width shared out in proportion to them.
            let mut max = vec![0f32; cols];
            for row in rows {
                for (c, cell) in row.cells.iter().enumerate() {
                    let w = cell
                        .text
                        .as_ref()
                        .map_or(0., |(p, _)| inline::layout(p, None, window).content_width);
                    max[c] = max[c].max(w + cell.padding.0 + cell.padding.1);
                }
            }
            let total: f32 = max.iter().sum();
            let widths: Vec<f32> = if total > 0. {
                max.iter().map(|m| m * width / total).collect()
            } else {
                vec![width / cols.max(1) as f32; cols]
            };
            let mut y = 0.;
            let mut laid_rows = Vec::new();
            for row in rows {
                let mut x = 0.;
                let mut cells = Vec::new();
                let mut h: f32 = 0.;
                for (c, cell) in row.cells.iter().enumerate() {
                    let w = widths[c];
                    let inner = (w - cell.padding.0 - cell.padding.1).max(0.);
                    let l = cell
                        .text
                        .as_ref()
                        .map(|(p, _)| Rc::new(inline::layout(p, Some(inner), window)));
                    h = h.max(l.as_ref().map_or(0., |l| l.height));
                    cells.push(LaidCell {
                        x,
                        width: w,
                        text: l,
                    });
                    x += w;
                }
                let height = row.padding.0 + h + row.padding.1;
                laid_rows.push(LaidRow {
                    top: y,
                    height,
                    cells,
                });
                y += height + if row.border.is_some() { 1. } else { 0. };
            }
            Laid {
                width,
                height: y,
                mt: margin.0,
                mb: margin.1,
                kind: LaidKind::Table { rows: laid_rows },
            }
        }
    }
}

/// The baseline of a laid-out node's first line, from its top.
fn first_baseline(l: &Laid) -> Option<f32> {
    match &l.kind {
        LaidKind::Text(t) => t.lines.first().map(|line| line.baseline),
        LaidKind::Box { children, .. } => children
            .first()
            .and_then(|(at, k)| first_baseline(k).map(|b| at.y + b)),
        LaidKind::Table { .. } => None,
    }
}

/// Snaps a box's edges to whole pixels, as a browser paints backgrounds and borders.
fn snap(b: Bounds<f32>) -> Bounds<Pixels> {
    let x0 = b.origin.x.round();
    let y0 = b.origin.y.round();
    let x1 = (b.origin.x + b.size.width).round();
    let y1 = (b.origin.y + b.size.height).round();
    Bounds::new(point(px(x0), px(y0)), size(px(x1 - x0), px(y1 - y0)))
}

/// What painting needs besides the layout: where to record the paragraphs, and what of each is selected.
pub struct Paint<'a> {
    pub geometry: &'a Geometry,
    pub selections: &'a [Option<Range<usize>>],
    pub selection_color: Hsla,
    pub marks: &'a [PassageMark],
    /// The document's: not scrolled through what's over it.
    pub hitbox: &'a gpui::Hitbox,
}

fn paint_node(
    node: &Node,
    laid: &Laid,
    origin: Point<f32>,
    p: &Paint,
    window: &mut Window,
    cx: &mut App,
) {
    match (node, &laid.kind) {
        (Node::Text { index, .. }, LaidKind::Text(l)) => {
            paint_text(*index, l, origin, p, window, cx)
        }
        (
            Node::Box {
                style,
                children: nodes,
                ..
            },
            LaidKind::Box { children, marker },
        ) => {
            let b = Bounds::new(origin, size(laid.width, laid.height));
            if style.background.is_some() || style.border_color.is_some() {
                let [bt, br, bb, bl] = style.border;
                let mut q = fill(snap(b), style.background.unwrap_or_default())
                    .corner_radii(Corners::all(px(style.radius)));
                if let Some(c) = style.border_color {
                    q = q
                        .border_widths(Edges {
                            top: px(bt),
                            right: px(br),
                            bottom: px(bb),
                            left: px(bl),
                        })
                        .border_color(c);
                }
                window.paint_quad(q);
            }
            if let Some((m, baseline)) = marker {
                paint_marker(m, origin, *baseline, window, cx);
            }
            let scrolled = if style.clip { style.scroll_x.get() } else { 0. };
            let paint_children = |window: &mut Window, cx: &mut App| {
                for (node, (at, child)) in nodes.iter().zip(children) {
                    paint_node(
                        node,
                        child,
                        point(origin.x + at.x - scrolled, origin.y + at.y),
                        p,
                        window,
                        cx,
                    );
                }
            };
            if style.clip {
                let [bt, br, bb, bl] = style.border;
                let inner = Bounds::new(
                    point(origin.x + bl, origin.y + bt),
                    size(laid.width - bl - br, laid.height - bt - bb),
                );
                // How far it scrolls: its content and the padding after it, less the box.
                let content = children
                    .iter()
                    .map(|(at, c)| at.x - bl + c.width + style.padding[1])
                    .fold(0f32, f32::max);
                let max = (content - inner.size.width).max(0.);
                if max > 0. {
                    let scroll = style.scroll_x.clone();
                    let (area, hitbox) = (snap(inner), p.hitbox.clone());
                    window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble
                            || !area.contains(&e.position)
                            || !hitbox.should_handle_scroll(window)
                        {
                            return;
                        }
                        let d = e.delta.pixel_delta(px(20.));
                        let dx = if d.x != px(0.) || !e.modifiers.shift {
                            d.x
                        } else {
                            d.y
                        };
                        let next = (scroll.get() - dx.as_f32()).clamp(0., max);
                        if next != scroll.get() {
                            scroll.set(next);
                            window.refresh();
                            cx.stop_propagation();
                        }
                    });
                }
                window.with_content_mask(
                    Some(ContentMask {
                        bounds: snap(inner),
                    }),
                    |window| paint_children(window, cx),
                );
            } else {
                paint_children(window, cx);
            }
        }
        (Node::Table { rows, .. }, LaidKind::Table { rows: laid_rows }) => {
            for (row, laid_row) in rows.iter().zip(laid_rows) {
                let (top, height) = (laid_row.top, laid_row.height);
                for (cell, laid_cell) in row.cells.iter().zip(&laid_row.cells) {
                    if let (Some((_, index)), Some(l)) = (&cell.text, &laid_cell.text) {
                        let at = point(
                            origin.x + laid_cell.x + cell.padding.0,
                            origin.y + top + row.padding.0,
                        );
                        paint_text(*index, l, at, p, window, cx);
                    }
                }
                if let Some(c) = row.border {
                    let b = Bounds::new(
                        point(origin.x, origin.y + top + height),
                        size(laid.width, 1.),
                    );
                    window.paint_quad(fill(snap(b), c));
                }
            }
        }
        _ => {}
    }
}

fn paint_text(
    index: usize,
    l: &Rc<inline::Layout>,
    origin: Point<f32>,
    p: &Paint,
    window: &mut Window,
    cx: &mut App,
) {
    let o = point(px(origin.x), px(origin.y));
    {
        let mut geometry = p.geometry.borrow_mut();
        if geometry.len() <= index {
            geometry.resize(index + 1, None);
        }
        geometry[index] = Some(Placed {
            bounds: Bounds::new(o, size(px(l.width), px(l.height))),
            layout: l.clone(),
        });
    }
    for m in p.marks.iter().filter(|m| m.block == index) {
        inline::paint_range(l, o, &m.range, m.color, window);
    }
    let sel = p.selections.get(index).and_then(|s| s.as_ref());
    inline::paint(l, o, sel, p.selection_color, window, cx);
}

fn paint_marker(m: &Marker, origin: Point<f32>, baseline: f32, window: &mut Window, cx: &mut App) {
    match m {
        Marker::Disc {
            diameter,
            dx,
            dy,
            color,
        } => {
            let c = point(origin.x - dx, origin.y + baseline - dy);
            let b = Bounds::new(
                point(px(c.x - diameter / 2.), px(c.y - diameter / 2.)),
                size(px(*diameter), px(*diameter)),
            );
            window.paint_quad(fill(b, *color).corner_radii(Corners::all(px(diameter / 2.))));
        }
        Marker::Number { para, gap, .. } => {
            let l = inline::layout(para, None, window);
            let first = l.lines.first().map_or(0., |line| line.baseline);
            let o = point(
                px(origin.x - gap - l.content_width),
                px(origin.y + baseline - first),
            );
            inline::paint(&Rc::new(l), o, None, gpui::transparent_black(), window, cx);
        }
    }
}

/// Each paragraph and table cell as a node of the accessibility tree, at its box: a paragraph, heading or code block
/// with its text, or with its links (`<a>` at their boxes, with `links`' attributes) and the text between them as
/// spans.
fn a11y_text(
    node: &Node,
    laid: &Laid,
    origin: Point<f32>,
    links: &LinkAttrs,
    on_select: Option<&OnA11ySelect>,
    marks: &[PassageMark],
    window: &Window,
) {
    match (node, &laid.kind) {
        (
            Node::Text {
                para, role, index, ..
            },
            LaidKind::Text(l),
        ) => {
            let select = on_select.map(|f| (f.clone(), *index));
            let extras = ParaA11y {
                links,
                select,
                highlights: highlights(para, *index, marks),
            };
            let whole = Bounds::new(
                point(px(origin.x), px(origin.y)),
                size(px(laid.width), px(laid.height)),
            );
            a11y_para(para, Some(l), role, whole, extras, window)
        }
        (
            Node::Box {
                children: nodes, ..
            },
            LaidKind::Box { children, .. },
        ) => {
            for (node, (at, child)) in nodes.iter().zip(children) {
                a11y_text(
                    node,
                    child,
                    point(origin.x + at.x, origin.y + at.y),
                    links,
                    on_select,
                    marks,
                    window,
                );
            }
        }
        (Node::Table { rows, .. }, LaidKind::Table { rows: laid_rows }) => {
            for (row, laid_row) in rows.iter().zip(laid_rows) {
                for (cell, laid_cell) in row.cells.iter().zip(&laid_row.cells) {
                    if let Some((para, index)) = &cell.text {
                        let at = point(origin.x + laid_cell.x, origin.y + laid_row.top);
                        let size = (laid_cell.width, laid_row.height);
                        let l = laid_cell.text.as_deref();
                        let whole = Bounds::new(
                            point(px(at.x), px(at.y)),
                            gpui::size(px(size.0), px(size.1)),
                        );
                        let extras = ParaA11y {
                            links,
                            select: None,
                            highlights: highlights(para, *index, marks),
                        };
                        a11y_para(para, l, &TextRole::Paragraph, whole, extras, window);
                    }
                }
            }
        }
        _ => {}
    }
}

/// A paragraph's marked passages, as the page's CSS highlights: `name:start-end` in UTF-16, `;` between.
fn highlights(para: &Paragraph, index: usize, marks: &[PassageMark]) -> Option<String> {
    let utf16 = |b: usize| para.text[..b.min(para.text.len())].encode_utf16().count();
    let found: Vec<String> = marks
        .iter()
        .filter(|m| m.block == index)
        .map(|m| format!("{}:{}-{}", m.name, utf16(m.range.start), utf16(m.range.end)))
        .collect();
    (!found.is_empty()).then(|| found.join(";"))
}

/// What a paragraph's node has besides its text: its links' attributes, what a selection in it does (with its block),
/// and its marked passages (`data-highlight`).
struct ParaA11y<'a> {
    links: &'a LinkAttrs,
    select: Option<(OnA11ySelect, usize)>,
    highlights: Option<String>,
}

/// [`a11y_text`]'s node for one paragraph, laid out as `layout` at `at`.
fn a11y_para(
    para: &Paragraph,
    layout: Option<&inline::Layout>,
    role: &TextRole,
    whole: Bounds<Pixels>,
    extras: ParaA11y,
    window: &Window,
) {
    use huntaway_a11y::{Node as A, Request, Role};
    let ParaA11y {
        links,
        select,
        highlights,
    } = extras;
    let at = point(f32::from(whole.origin.x), f32::from(whole.origin.y));
    let node = match role {
        TextRole::Paragraph => A::new(Role::Paragraph),
        TextRole::Heading(level) => A::new(Role::Heading(*level)),
        TextRole::Code(Some(lang)) => A::new(Role::Pre).attr("data-lang", lang.clone()),
        TextRole::Code(None) => A::new(Role::Pre),
    };
    let node = match highlights {
        Some(h) => node.attr("data-highlight", h),
        None => node,
    };
    // Highlighted code: its runs as spans of their colours (HighlightedCode's `<span style="color: …">`).
    if matches!(role, TextRole::Code(Some(_))) {
        let open = huntaway_a11y::begin(node, whole, window);
        for (color, text) in para.color_runs() {
            let c = gpui::Rgba::from(color);
            let hex = format!(
                "color:#{:02x}{:02x}{:02x}",
                (c.r * 255.).round() as u8,
                (c.g * 255.).round() as u8,
                (c.b * 255.).round() as u8
            );
            let span = A::new(Role::Text)
                .text(text.to_owned())
                .inline()
                .attr("style", hex);
            huntaway_a11y::leaf(span, whole, window);
        }
        huntaway_a11y::end(open);
        return;
    }
    let segments = para.segments();
    if segments.iter().all(|(link, _)| link.is_none()) {
        let mut node = node.text(para.text.clone());
        if let Some((f, block)) = select {
            let text = para.text.clone();
            node = node.handler(move |request, window, cx| {
                if let Request::Select { selection } = request {
                    let at = |u: usize| byte_of_utf16(&text, u);
                    f(block, at(selection.start)..at(selection.end), window, cx);
                }
            });
        }
        huntaway_a11y::leaf(node, whole, window);
        return;
    }
    let boxes = layout.map(inline::link_boxes).unwrap_or_default();
    let open = huntaway_a11y::begin(node, whole, window);
    for (link, text) in segments {
        let Some(link) = link else {
            // Bare text in the paragraph, as the DOM has it round a link (so a text match finds the paragraph).
            let run = huntaway_a11y::text_node(text.to_owned()).attr("data-a11y-inline", "");
            huntaway_a11y::leaf(run, whole, window);
            continue;
        };
        let mut a = A::new(Role::Link).text(text.to_owned());
        for (k, v) in links.get(link).into_iter().flatten() {
            a = a.attr(k.clone(), v.clone());
        }
        let b = boxes
            .iter()
            .filter(|(_, i)| *i == link)
            .map(|(b, _)| *b)
            .reduce(|a, b| a.union(&b))
            .map_or(whole, |b| {
                Bounds::new(point(b.origin.x + px(at.x), b.origin.y + px(at.y)), b.size)
            });
        huntaway_a11y::leaf(a, b, window);
    }
    huntaway_a11y::end(open);
}

/// The byte offset in `text` of UTF-16 offset `u` (as the DOM counts).
fn byte_of_utf16(text: &str, u: usize) -> usize {
    let mut n = 0;
    for (i, c) in text.char_indices() {
        if n >= u {
            return i;
        }
        n += c.len_utf16();
    }
    text.len()
}

/// The links' boxes in a laid-out node, at `origin`.
fn link_boxes(node: &Node, laid: &Laid, origin: Point<f32>, out: &mut Vec<Bounds<Pixels>>) {
    let mut add = |l: &inline::Layout, at: Point<f32>| {
        for (b, _) in inline::link_boxes(l) {
            out.push(Bounds::new(
                point(b.origin.x + px(at.x), b.origin.y + px(at.y)),
                b.size,
            ));
        }
    };
    match (node, &laid.kind) {
        (Node::Text { .. }, LaidKind::Text(l)) => add(l, origin),
        (
            Node::Box {
                children: nodes, ..
            },
            LaidKind::Box { children, .. },
        ) => {
            for (node, (at, child)) in nodes.iter().zip(children) {
                link_boxes(node, child, point(origin.x + at.x, origin.y + at.y), out);
            }
        }
        (Node::Table { rows, .. }, LaidKind::Table { rows: laid_rows }) => {
            for (row, laid_row) in rows.iter().zip(laid_rows) {
                for (cell, laid_cell) in row.cells.iter().zip(&laid_row.cells) {
                    if let Some(l) = &laid_cell.text {
                        add(
                            l,
                            point(
                                origin.x + laid_cell.x + cell.padding.0,
                                origin.y + laid_row.top + row.padding.0,
                            ),
                        );
                    }
                }
            }
        }
        _ => {}
    }
}

/// The layout last made, and the width it was made at.
pub type LayoutCache = Rc<RefCell<Option<(f32, Rc<Laid>)>>>;

/// The element: a document's root box, laid out at its width and painted.
pub struct Document {
    pub root: Rc<Node>,
    pub cache: LayoutCache,
    pub geometry: Geometry,
    pub selections: Rc<Vec<Option<Range<usize>>>>,
    pub selection_color: Hsla,
    /// Its links' attributes on the React page, for the accessibility tree.
    pub links: LinkAttrs,
    /// What a paragraph's text selected in the accessibility tree's mirror selects: `(block, UTF-16 range)`.
    pub on_select: Option<OnA11ySelect>,
    /// The passages marked in its text.
    pub marks: Rc<Vec<PassageMark>>,
}

pub struct Prepainted {
    laid: Rc<Laid>,
    hitbox: Hitbox,
    links: Vec<Hitbox>,
}

fn cached(cache: &LayoutCache, root: &Node, width: f32, window: &Window) -> Rc<Laid> {
    if let Some((w, l)) = cache.borrow().as_ref()
        && (*w - width).abs() < 0.01
    {
        return l.clone();
    }
    let l = Rc::new(layout(root, width, window));
    *cache.borrow_mut() = Some((width, l.clone()));
    l
}

impl Element for Document {
    type RequestLayoutState = ();
    type PrepaintState = Prepainted;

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
        let mut style = Style::default();
        style.size.width = gpui::relative(1.).into();
        let root = self.root.clone();
        let cache = self.cache.clone();
        let id = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.map(|w| w.as_f32()).or(match available.width {
                gpui::AvailableSpace::Definite(w) => Some(w.as_f32()),
                _ => None,
            });
            let Some(width) = width else {
                return size(px(0.), px(0.));
            };
            let l = cached(&cache, &root, width, window);
            size(px(width), px(l.height))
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
    ) -> Prepainted {
        let laid = cached(&self.cache, &self.root, bounds.size.width.as_f32(), window);
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let mut boxes = Vec::new();
        let o = point(bounds.origin.x.as_f32(), bounds.origin.y.as_f32());
        link_boxes(&self.root, &laid, o, &mut boxes);
        if huntaway_a11y::enabled() {
            a11y_text(
                &self.root,
                &laid,
                o,
                &self.links,
                self.on_select.as_ref(),
                &self.marks,
                window,
            );
        }
        let links = boxes
            .into_iter()
            .map(|b| window.insert_hitbox(b, HitboxBehavior::Normal))
            .collect();
        Prepainted {
            laid,
            hitbox,
            links,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepainted: &mut Prepainted,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.set_cursor_style(CursorStyle::IBeam, &prepainted.hitbox);
        for link in &prepainted.links {
            window.set_cursor_style(CursorStyle::PointingHand, link);
        }
        self.geometry.borrow_mut().clear();
        let p = Paint {
            geometry: &self.geometry,
            selections: &self.selections,
            selection_color: self.selection_color,
            marks: &self.marks,
            hitbox: &prepainted.hitbox,
        };
        let o = point(bounds.origin.x.as_f32(), bounds.origin.y.as_f32());
        let laid = prepainted.laid.clone();
        paint_node(&self.root, &laid, o, &p, window, cx);
    }
}
