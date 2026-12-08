//! A laid-out paragraph on the screen: painted, and what of its text and links is at a point.

use super::*;

/// A shaped text's glyphs from the left: where each is, and its byte of the text. The shaper gives those of text that runs
/// right to left in either order.
fn from_left(line: &ShapedLine) -> Vec<(f32, usize)> {
    let glyphs = line.runs.iter().flat_map(|r| &r.glyphs);
    let mut out: Vec<_> = glyphs.map(|g| (f(g.position.x), g.index)).collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// The index in a fragment's text nearest to `x` in it.
fn index_in(line: &ShapedLine, rtl: bool, x: f32) -> usize {
    if !rtl {
        return line.closest_index_for_x(px(x));
    }
    // A glyph's right is where its character starts, and its left where the next one does.
    let glyphs = from_left(line);
    let mut left = line.len();
    for (n, &(from, index)) in glyphs.iter().enumerate() {
        let to = glyphs.get(n + 1).map_or(f(line.width), |g| g.0);
        if x < (from + to) / 2. {
            return left;
        }
        left = index;
    }
    left
}

/// The x of `index` in a fragment, from its left.
fn x_in(fr: &Frag, index: usize) -> f32 {
    let index = index.clamp(fr.range.start, fr.range.end) - fr.range.start;
    match &fr.kind {
        // The left of what comes before it.
        FragKind::Text { line, .. } if fr.rtl => from_left(line)
            .into_iter()
            .find(|g| g.1 < index)
            .map_or(f(line.width), |g| g.0),
        FragKind::Text { line, .. } => f(line.x_for_index(index)),
        _ if index > 0 => fr.width,
        _ => 0.,
    }
}

/// Where `range` of the text is on `line`: from and to, for each part of it that's apart from the others.
fn spans(line: &Line, range: &Range<usize>) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = vec![];
    for fr in &line.frags {
        let (s, e) = (range.start.max(fr.range.start), range.end.min(fr.range.end));
        if s >= e {
            continue;
        }
        let (a, b) = (fr.x + x_in(fr, s), fr.x + x_in(fr, e));
        let (from, to) = (a.min(b), a.max(b));
        match out.last_mut() {
            Some(last) if from - last.1 < 1. => last.1 = to,
            _ => out.push((from, to)),
        }
    }
    out
}

/// A painted paragraph's place on the screen, for hit-testing.
#[derive(Clone)]
pub struct Placed {
    pub bounds: Bounds<Pixels>,
    pub layout: Rc<Layout>,
}

impl Placed {
    /// The index in the text nearest to `pos` (on the line at its height, or the nearest line).
    pub fn index_at(&self, pos: Point<Pixels>) -> usize {
        let y = f(pos.y - self.bounds.origin.y);
        let x = f(pos.x - self.bounds.origin.x);
        let lines = &self.layout.lines;
        let Some(line) = lines
            .iter()
            .find(|l| y < l.top + self.layout.line_height)
            .or(lines.last())
        else {
            return 0;
        };
        if y < 0. {
            return lines.first().map_or(0, |l| l.range.start);
        }
        for fr in &line.frags {
            if x < fr.x + fr.width {
                if x <= fr.x {
                    return if fr.rtl { fr.range.end } else { fr.range.start };
                }
                return match &fr.kind {
                    FragKind::Text { line: shaped, .. } => {
                        fr.range.start + index_in(shaped, fr.rtl, x - fr.x)
                    }
                    _ => {
                        if x - fr.x < fr.width / 2. {
                            fr.range.start
                        } else {
                            fr.range.end
                        }
                    }
                };
            }
        }
        line.range.end
    }

    /// The x of `index` on its line, and the line.
    fn x_for(&self, index: usize) -> Option<(usize, f32)> {
        for (n, line) in self.layout.lines.iter().enumerate() {
            for fr in &line.frags {
                if index >= fr.range.start && index <= fr.range.end {
                    return Some((n, fr.x + x_in(fr, index)));
                }
            }
            if index <= line.range.end && line.frags.is_empty() {
                return Some((n, 0.));
            }
        }
        None
    }

    /// The link (index) at `pos`, if it's over one.
    pub fn link_at(&self, pos: Point<Pixels>) -> Option<usize> {
        let y = f(pos.y - self.bounds.origin.y);
        let x = f(pos.x - self.bounds.origin.x);
        let line = self
            .layout
            .lines
            .iter()
            .find(|l| y >= l.top && y < l.top + self.layout.line_height)?;
        line.frags.iter().find_map(|fr| match &fr.kind {
            FragKind::Text { style, .. } | FragKind::Icon { style, .. }
                if x >= fr.x && x < fr.x + fr.width =>
            {
                style.link
            }
            _ => None,
        })
    }
}

/// Where the painted paragraphs are, by their index in the document, as last painted.
pub type Geometry = Rc<RefCell<Vec<Option<Placed>>>>;

/// Paints `range` of a paragraph laid out as `layout` at `origin` as a background of `color` (a marked passage).
pub fn paint_range(
    layout: &Rc<Layout>,
    origin: Point<Pixels>,
    range: &Range<usize>,
    color: Hsla,
    window: &mut Window,
) {
    let placed = Placed {
        bounds: Bounds::new(origin, size(px(layout.width), px(layout.height))),
        layout: layout.clone(),
    };
    for (n, line) in layout.lines.iter().enumerate() {
        let (s, e) = (
            range.start.max(line.range.start),
            range.end.min(line.range.end),
        );
        if s >= e {
            continue;
        }
        if line.frags.iter().any(|f| f.rtl) {
            for (x0, x1) in spans(line, range) {
                let b = Bounds::new(
                    origin + point(px(x0), px(line.top)),
                    size(px(x1 - x0), px(layout.line_height)),
                );
                window.paint_quad(fill(b, color));
            }
            continue;
        }
        let x = |o: usize| placed.x_for(o).filter(|(m, _)| *m == n).map(|(_, x)| x);
        let x0 = x(s).unwrap_or(0.);
        let x1 = x(e).unwrap_or(x0);
        let b = Bounds::new(
            origin + point(px(x0), px(line.top)),
            size(px((x1 - x0).max(0.)), px(layout.line_height)),
        );
        window.paint_quad(fill(b, color));
    }
}

/// Paints a paragraph laid out as `layout` at `origin`, with `selection` (a range of its text) shown.
pub fn paint(
    layout: &Rc<Layout>,
    origin: Point<Pixels>,
    selection: Option<&Range<usize>>,
    selection_color: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let placed = Placed {
        bounds: Bounds::new(origin, size(px(layout.width), px(layout.height))),
        layout: layout.clone(),
    };
    // Inline code's backgrounds, under the selection and the text.
    for &(x0, x1, n, color, a, d) in &layout.code_boxes {
        let line = &layout.lines[n];
        let top = line.baseline - a - CODE_PAD_Y;
        let b = Bounds::new(
            origin + point(px(x0), px(top)),
            size(px(x1 - x0), px(a + d + 2. * CODE_PAD_Y)),
        );
        window.paint_quad(fill(b, color).corner_radii(Corners::all(px(CODE_RADIUS))));
    }

    if let Some(sel) = selection
        && !sel.is_empty()
    {
        let len = layout.lines.last().map_or(0, |l| l.range.end);
        for (n, line) in layout.lines.iter().enumerate() {
            let (s, e) = (sel.start.max(line.range.start), sel.end.min(line.range.end));
            let last = n + 1 == layout.lines.len();
            let through = sel.end > line.range.end && (!last || sel.end > len);
            if s > e || (s == e && !through) {
                continue;
            }
            if line.frags.iter().any(|f| f.rtl) {
                let mut parts = spans(line, sel);
                if through {
                    parts.push((line.width, line.width + layout.line_height / 4.));
                }
                for (x0, x1) in parts {
                    let b = Bounds::new(
                        origin + point(px(x0), px(line.top)),
                        size(px(x1 - x0), px(layout.line_height)),
                    );
                    window.paint_quad(fill(b, selection_color));
                }
                continue;
            }
            let x0 = placed
                .x_for(s)
                .filter(|(m, _)| *m == n)
                .map_or(0., |(_, x)| x);
            let mut x1 = placed
                .x_for(e)
                .filter(|(m, _)| *m == n)
                .map_or(x0, |(_, x)| x);
            if through {
                // The line's break is selected too: a space's width past its end.
                x1 += layout.line_height / 4.;
            }
            let b = Bounds::new(
                origin + point(px(x0), px(line.top)),
                size(px((x1 - x0).max(0.)), px(layout.line_height)),
            );
            window.paint_quad(fill(b, selection_color));
        }
    }

    for line in &layout.lines {
        let baseline = (f(origin.y) + line.baseline).round();
        for fr in &line.frags {
            let x = f(origin.x) + fr.x;
            match &fr.kind {
                FragKind::Text {
                    line: shaped,
                    style,
                    ascent,
                    descent,
                } => {
                    let base = baseline - style.raise;
                    let o = point(px(x), px(base - ascent));
                    let _ =
                        shaped.paint(o, px(ascent + descent), TextAlign::Left, None, window, cx);
                    if style.underline {
                        let t = (style.size / 14.).max(1.).round();
                        let y = base + (style.size * 0.106).floor().max(1.);
                        let b = Bounds::new(point(px(x), px(y)), size(px(fr.width), px(t)));
                        window.paint_quad(fill(b, style.color));
                    }
                    if style.strike {
                        let t = (style.size / 14.).max(1.).round();
                        let y = base - (style.size * 0.3).round();
                        let b = Bounds::new(point(px(x), px(y)), size(px(fr.width), px(t)));
                        window.paint_quad(fill(b, style.color));
                    }
                }
                FragKind::Space => {}
                FragKind::Checkbox(done) => paint_checkbox(point(x, baseline - 13.), *done, window),
                FragKind::Icon {
                    path,
                    size: s,
                    drop,
                    style,
                } => {
                    let b =
                        Bounds::new(point(px(x), px(baseline + drop - s)), size(px(*s), px(*s)));
                    let _ = window.paint_svg(
                        b,
                        path.clone(),
                        None,
                        gpui::TransformationMatrix::unit(),
                        style.color,
                        cx,
                    );
                }
            }
        }
    }
}

/// The link fragments of a laid-out paragraph: their bounds (relative to it) and links.
pub fn link_boxes(layout: &Layout) -> Vec<(Bounds<Pixels>, usize)> {
    let mut out = Vec::new();
    for line in &layout.lines {
        for fr in &line.frags {
            let link = match &fr.kind {
                FragKind::Text { style, .. } | FragKind::Icon { style, .. } => style.link,
                _ => None,
            };
            if let Some(link) = link {
                out.push((
                    Bounds::new(
                        point(px(fr.x), px(line.top)),
                        size(px(fr.width), px(layout.line_height)),
                    ),
                    link,
                ));
            }
        }
    }
    out
}

/// A disabled checkbox as Chromium draws one with a dark colour scheme: 13px, rounded; ticked, light grey with a dark
/// tick; not, dark grey with a lighter edge.
fn paint_checkbox(o: Point<f32>, done: bool, window: &mut Window) {
    let b = Bounds::new(point(px(o.x), px(o.y)), size(px(13.), px(13.)));
    if done {
        window.paint_quad(fill(b, gpui::rgb(0x757575)).corner_radii(Corners::all(px(2.))));
        let mut path = PathBuilder::stroke(px(1.6));
        path.move_to(point(px(o.x + 3.), px(o.y + 7.)));
        path.line_to(point(px(o.x + 5.5), px(o.y + 9.5)));
        path.line_to(point(px(o.x + 10.), px(o.y + 3.3)));
        if let Ok(p) = path.build() {
            window.paint_path(p, gpui::rgb(0x3b3b3b));
        }
    } else {
        window.paint_quad(
            fill(b, gpui::rgb(0x3b3b3b))
                .corner_radii(Corners::all(px(2.)))
                .border_widths(px(1.))
                .border_color(gpui::rgb(0x626262)),
        );
    }
}
