//! The code editor's lines, drawn as Monaco draws them: the numbers in a gutter that doesn't scroll sideways, then
//! (after `lineDecorationsWidth`) the text in the highlighter's colours, only the lines in view shaped. Under the text:
//! the owner's line marks, the current line, find's matches, the selection, the bracket match's boxes and the indent
//! guides; over it the diagnostics' squiggles (as wavy underlines) and the caret. What it laid out is kept on the editor
//! ([`CodeLayout`]) for the mouse, Up and Down, and the input method.

use std::ops::Range;

use gpui::{
    App, Bounds, ContentMask, ElementId, ElementInputHandler, Entity, Font, FontStyle, FontWeight,
    GlobalElementId, Hsla, InspectorElementId, LayoutId, Pixels, Point, ShapedLine, SharedString,
    Style, TextAlign, TextRun, UnderlineStyle, Window, fill, font, outline, point, px, relative,
    size,
};

use super::{CodeEditor, StyledRun, edit};
use crate::buffer::Buffer;

/// A line of the text with its tabs as spaces (to the next stop), and where each of its bytes went.
pub(crate) struct Shown {
    pub text: String,
    /// For each byte offset in the line (and its end), the offset in `text`.
    pub map: Vec<usize>,
}

pub(crate) fn shown(line: &str, tab: usize) -> Shown {
    let mut text = String::with_capacity(line.len());
    let mut map = vec![0; line.len() + 1];
    let mut col = 0;
    for (i, c) in line.char_indices() {
        for k in 0..c.len_utf8() {
            map[i + k] = text.len();
        }
        if c == '\t' {
            let n = tab - col % tab;
            text.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            text.push(c);
            col += 1;
        }
    }
    map[line.len()] = text.len();
    Shown { text, map }
}

/// What the last paint laid out.
pub(crate) struct CodeLayout {
    /// The element's box on the window.
    pub bounds: Bounds<Pixels>,
    pub scroll: Point<Pixels>,
    pub line_height: Pixels,
    pub padding: Pixels,
    /// Where the text starts, from the element's left (the gutter's width and the decorations').
    pub text_left: Pixels,
    pub char_width: Pixels,
    pub tab: usize,
    /// The lines in view, shaped: (line, its line as shown, shaped).
    pub lines: Vec<(usize, Shown, ShapedLine)>,
    pub content: gpui::Size<Pixels>,
}

impl CodeLayout {
    fn line_top(&self, line: usize) -> Pixels {
        self.padding + self.line_height * line as f32
    }

    /// The x of `offset` in its line, from the text's left (unscrolled).
    pub fn x_for(&self, buffer: &Buffer, offset: usize) -> Pixels {
        let line = buffer.line_of(offset);
        let start = buffer.line_start(line);
        if let Some((_, s, shaped)) = self.lines.iter().find(|(l, _, _)| *l == line) {
            let i = (offset - start).min(s.map.len() - 1);
            return shaped.x_for_index(s.map[i]);
        }
        let text = buffer.line(line);
        let s = shown(&text, self.tab);
        let i = (offset - start).min(s.map.len() - 1);
        self.char_width * s.text[..s.map[i]].chars().count() as f32
    }

    /// The offset nearest `x` (from the text's left, unscrolled) on line `line`.
    pub fn offset_in_line(&self, buffer: &Buffer, line: usize, x: Pixels) -> usize {
        let start = buffer.line_start(line);
        let text = buffer.line(line);
        let s = shown(&text, self.tab);
        let at = match self.lines.iter().find(|(l, _, _)| *l == line) {
            Some((_, _, shaped)) => shaped.closest_index_for_x(x.max(px(0.))),
            None => {
                let col = (x / self.char_width).round().max(0.) as usize;
                s.text
                    .char_indices()
                    .nth(col)
                    .map_or(s.text.len(), |(i, _)| i)
            }
        };
        // Back from the shown text to the line's: the first byte shown at or after it.
        let i = s.map.iter().position(|&m| m >= at).unwrap_or(text.len());
        start + i
    }

    /// The offset nearest a point on the window.
    pub fn offset_for(&self, buffer: &Buffer, p: Point<Pixels>) -> usize {
        let y = p.y - self.bounds.top() + self.scroll.y - self.padding;
        let line = if y < px(0.) {
            0
        } else {
            ((y / self.line_height) as usize).min(buffer.line_count().saturating_sub(1))
        };
        let x = p.x - self.bounds.left() - self.text_left + self.scroll.x;
        self.offset_in_line(buffer, line, x)
    }

    /// The offset of the character under a point on the window, if it's over one (for hovers).
    pub fn text_offset_at(&self, buffer: &Buffer, p: Point<Pixels>) -> Option<usize> {
        if !self.bounds.contains(&p) {
            return None;
        }
        let y = p.y - self.bounds.top() + self.scroll.y - self.padding;
        if y < px(0.) {
            return None;
        }
        let line = (y / self.line_height) as usize;
        if line >= buffer.line_count() {
            return None;
        }
        let x = p.x - self.bounds.left() - self.text_left + self.scroll.x;
        let (_, _, shaped) = self.lines.iter().find(|(l, _, _)| *l == line)?;
        if x < px(0.) || x >= shaped.width {
            return None;
        }
        let at = shaped.index_for_x(x)?;
        // Of the line as it is now: it may have changed since it was painted.
        let now = shown(&buffer.line(line), self.tab);
        let i = now.map.iter().position(|&m| m >= at)?;
        Some(buffer.line_start(line) + i)
    }

    /// Where `offset` is drawn, on the window (its line's top).
    pub fn point_of(&self, buffer: &Buffer, offset: usize) -> Point<Pixels> {
        let line = buffer.line_of(offset);
        point(
            self.bounds.left() + self.text_left + self.x_for(buffer, offset) - self.scroll.x,
            self.bounds.top() + self.line_top(line) - self.scroll.y,
        )
    }

    pub fn most_scroll(&self) -> Point<Pixels> {
        point(
            (self.content.width - (self.bounds.size.width - self.text_left)).max(px(0.)),
            (self.content.height - self.bounds.size.height).max(px(0.)),
        )
    }
}

/// The editor as Monaco's DOM has it, for the accessibility mirror (where a check reads Monaco's classes): the editor
/// (`.monaco-editor`), its lines in view (`.view-lines` > `.view-line`, each its text), the owner's marked lines
/// (`.guide-lines`) and the errors' squiggles (`.squiggly-error`), each at its box.
fn a11y_lines(
    lay: &CodeLayout,
    buffer: &Buffer,
    marks: &[super::LineMark],
    diagnostics: &[super::Diagnostic],
    window: &Window,
) {
    use huntaway_a11y::{Node, Role};
    let class = |c: &'static str| Node::new(Role::Generic).attr("class", c);
    let b = lay.bounds;
    let text_left = b.left() + lay.text_left;
    let row = |line: usize, left: Pixels, width: Pixels| {
        Bounds::new(
            point(left, b.top() + lay.line_top(line) - lay.scroll.y),
            size(width.max(px(1.)), lay.line_height),
        )
    };
    let editor = huntaway_a11y::begin(class("monaco-editor"), b, window);
    let shown = |line: usize| lay.lines.iter().any(|(l, _, _)| *l == line);
    for m in marks {
        for line in (m.first..=m.last).filter(|l| shown(*l)) {
            huntaway_a11y::leaf(
                class("guide-lines"),
                row(line, b.left(), b.size.width),
                window,
            );
        }
    }
    for d in diagnostics
        .iter()
        .filter(|d| d.severity == super::Severity::Error)
    {
        let line = buffer.line_of(d.range.start.min(buffer.len()));
        if !shown(line) {
            continue;
        }
        let end = d
            .range
            .end
            .max(d.range.start + 1)
            .min(buffer.line_start(line) + buffer.line(line).len());
        let x0 = lay.x_for(buffer, d.range.start.min(buffer.len()));
        let x1 = lay.x_for(buffer, end.max(d.range.start).min(buffer.len()));
        let left = text_left + x0 - lay.scroll.x;
        huntaway_a11y::leaf(class("squiggly-error"), row(line, left, x1 - x0), window);
    }
    // The lines last, over the marks and squiggles (which are under the text, as Monaco's layers are).
    let text_box = Bounds::new(
        point(text_left, b.top()),
        size(b.size.width - lay.text_left, b.size.height),
    );
    let lines = huntaway_a11y::begin(class("view-lines"), text_box, window);
    for (line, s, shaped) in &lay.lines {
        let node = class("view-line").text(s.text.clone());
        let left = text_left - lay.scroll.x;
        let open = huntaway_a11y::begin(node, row(*line, left, shaped.width), window);
        // Its words, each at its box (Monaco's token spans), for a check that points at one.
        let mut start = None;
        for (i, c) in s.text.char_indices().chain([(s.text.len(), ' ')]) {
            let word = c.is_alphanumeric() || c == '_' || c == '$';
            match (start, word) {
                (None, true) => start = Some(i),
                (Some(a), false) => {
                    let (x0, x1) = (shaped.x_for_index(a), shaped.x_for_index(i));
                    let span = Node::new(Role::Text).text(s.text[a..i].to_owned());
                    huntaway_a11y::leaf(span, row(*line, left + x0, x1 - x0), window);
                    start = None;
                }
                _ => {}
            }
        }
        huntaway_a11y::end(open);
    }
    huntaway_a11y::end(lines);
    huntaway_a11y::end(editor);
}

pub(crate) struct CodeElement {
    pub editor: Entity<CodeEditor>,
}

pub(crate) struct Prepainted {
    layout: Option<CodeLayout>,
}

fn rgb_of(c: u32) -> Hsla {
    gpui::rgb(c).into()
}

/// A line's runs, as GPUI's text runs over the shown text: the highlighter's colours, with the diagnostics' and the
/// input method's underlines.
fn text_runs(
    s: &Shown,
    line_len: usize,
    runs: Option<&Vec<StyledRun>>,
    underlines: &[(Range<usize>, UnderlineStyle)],
    base: &Font,
    text: Hsla,
) -> Vec<TextRun> {
    // Boundaries in the line's bytes: where a colour or an underline starts or ends.
    let mut styled: Vec<(usize, Hsla, bool, bool)> = Vec::new();
    let mut at = 0;
    if let Some(runs) = runs {
        for r in runs {
            let end = (at + r.len).min(line_len);
            if end > at {
                styled.push((end, rgb_of(r.color), r.italic, r.bold));
            }
            at = end;
        }
    }
    if at < line_len {
        styled.push((line_len, text, false, false));
    }
    let mut cuts: Vec<usize> = styled.iter().map(|s| s.0).collect();
    for (r, _) in underlines {
        cuts.push(r.start.min(line_len));
        cuts.push(r.end.min(line_len));
    }
    cuts.push(line_len);
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = Vec::new();
    let mut from = 0;
    for cut in cuts {
        if cut <= from {
            continue;
        }
        let (_, color, italic, bold) = styled
            .iter()
            .find(|s| s.0 > from)
            .copied()
            .unwrap_or((line_len, text, false, false));
        let underline = underlines
            .iter()
            .find(|(r, _)| r.start <= from && from < r.end)
            .map(|(_, u)| *u);
        let len = s.map[cut] - s.map[from];
        if len > 0 {
            let mut f = base.clone();
            if italic {
                f.style = FontStyle::Italic;
            }
            if bold {
                f.weight = FontWeight::BOLD;
            }
            out.push(TextRun {
                len,
                font: f,
                color,
                background_color: None,
                underline,
                strikethrough: None,
            });
        }
        from = cut;
    }
    out
}

impl gpui::Element for CodeElement {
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
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepainted {
        let runs = self.editor.update(cx, |e, _| e.runs());
        let (autoscroll, reveal) = self
            .editor
            .update(cx, |e, _| (e.take_autoscroll(), e.take_reveal()));
        let editor = self.editor.read(cx);
        let style = editor.style.clone();
        let buffer = &editor.buffer;
        let tab = editor.indent.tab_size.max(1);
        let base = font(style.font_family.clone());
        let lh = style.line_height;
        let count = buffer.line_count().max(1);
        let shape = |t: &str, window: &mut Window| {
            window.text_system().shape_line(
                SharedString::from(t.to_string()),
                style.font_size,
                &[TextRun {
                    len: t.len(),
                    font: base.clone(),
                    color: style.text,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
            )
        };
        let digit = shape("0", window).width;
        let digits = style.number_chars.max(count.to_string().len());
        let numbers = (digit * digits as f32).round();
        let text_left = numbers + style.decorations;
        // The widest line, by its columns (mono).
        let widest = (0..count)
            .map(|l| shown(&buffer.line(l), tab).text.chars().count())
            .max()
            .unwrap_or(0);
        let content = size(
            digit * widest as f32 + digit,
            lh * count as f32 + style.padding * 2.,
        );
        let mut scroll = editor.scroll;
        let view_h = bounds.size.height;
        let view_w = bounds.size.width - text_left;
        // Monaco's `revealLineNearTop`.
        if let Some(line) = reveal {
            let top = style.padding + lh * line as f32;
            let gap = (lh * 5.).max(view_h * 0.2);
            scroll.y = (top + lh - view_h).max(top - gap);
        }
        let mut lay = CodeLayout {
            bounds,
            scroll,
            line_height: lh,
            padding: style.padding,
            text_left,
            char_width: digit,
            tab,
            lines: vec![],
            content,
        };
        let cursor = buffer.cursor();
        let cursor_line = buffer.line_of(cursor);
        if autoscroll {
            let top = lay.line_top(cursor_line);
            if top < scroll.y {
                scroll.y = top;
            } else if top + lh > scroll.y + view_h {
                scroll.y = top + lh - view_h;
            }
            let x = lay.x_for(buffer, cursor);
            if x < scroll.x {
                scroll.x = (x - digit * 4.).max(px(0.));
            } else if x + px(2.) > scroll.x + view_w {
                scroll.x = x + px(2.) + digit * 4. - view_w;
            }
        }
        let most = lay.most_scroll();
        scroll.x = scroll.x.clamp(px(0.), most.x);
        scroll.y = scroll.y.clamp(px(0.), most.y);
        lay.scroll = scroll;

        // The lines in view, shaped.
        let first = (((scroll.y - style.padding) / lh).floor().max(0.)) as usize;
        let last = ((((scroll.y + view_h - style.padding) / lh).ceil()) as usize).min(count);
        let diagnostics = editor.diagnostics.clone();
        let marked = buffer.marked();
        for line in first..last.max(first) {
            let start = buffer.line_start(line);
            let text = buffer.line(line);
            let end = start + text.len();
            let s = shown(&text, tab);
            let mut underlines: Vec<(Range<usize>, UnderlineStyle)> = diagnostics
                .iter()
                .filter(|d| d.range.start <= end && d.range.end >= start)
                .map(|d| {
                    let a = d.range.start.max(start) - start;
                    // A diagnostic of no length is shown under the character there (or the line's end).
                    let b = (d.range.end.max(d.range.start + 1)).min(end).max(a + 1) - start;
                    (
                        a..b.min(text.len().max(a)),
                        UnderlineStyle {
                            thickness: px(1.),
                            color: Some(d.severity.color()),
                            wavy: true,
                        },
                    )
                })
                .filter(|(r, _)| !r.is_empty())
                .collect();
            if let Some(m) = &marked
                && m.start <= end
                && m.end >= start
            {
                underlines.push((
                    m.start.max(start) - start..m.end.min(end) - start,
                    UnderlineStyle {
                        thickness: px(1.),
                        color: Some(style.text),
                        wavy: false,
                    },
                ));
            }
            let tr = text_runs(
                &s,
                text.len(),
                runs.as_ref().and_then(|r| r.get(line)),
                &underlines,
                &base,
                style.text,
            );
            let shaped = window.text_system().shape_line(
                SharedString::from(s.text.clone()),
                style.font_size,
                &tr,
                None,
            );
            lay.lines.push((line, s, shaped));
        }
        if huntaway_a11y::enabled() {
            a11y_lines(&lay, buffer, editor.marks(), &diagnostics, window);
        }
        Prepainted { layout: Some(lay) }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepainted,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(lay) = prepaint.layout.take() else {
            return;
        };
        let editor = self.editor.read(cx);
        let focus = editor.focus_handle_ref().clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        let style = editor.style.clone();
        let buffer = editor.buffer.clone();
        let focused = focus.is_focused(window);
        let sel = buffer.selection();
        let cursor = buffer.cursor();
        let cursor_line = buffer.line_of(cursor);
        let lh = lay.line_height;
        let count = buffer.line_count().max(1);
        let text_x = bounds.left() + lay.text_left - lay.scroll.x;
        let top_of = |line: usize| bounds.top() + lay.padding + lh * line as f32 - lay.scroll.y;
        let content_left = bounds.left() + lay.text_left;
        let right = bounds.right();
        let (matches, current) = editor.find_ranges();
        let marks = editor.marks().to_vec();
        let bracket = edit::matching_bracket(&buffer.text(), cursor);
        let text = buffer.text();
        let caret_on = focused && editor.caret_shown() && sel.is_empty();
        let hovered = editor.hovered_now();

        // The text area, clipped at the gutter.
        let text_mask = Bounds::from_corners(
            point(content_left, bounds.top()),
            point(bounds.right(), bounds.bottom()),
        );
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            window.with_content_mask(Some(ContentMask { bounds: text_mask }), |window| {
                // Whole-line backgrounds: the owner's marks, then the current line.
                for (line, _, _) in &lay.lines {
                    let y = top_of(*line);
                    for m in &marks {
                        if m.first <= *line && *line <= m.last {
                            window.paint_quad(fill(
                                Bounds::from_corners(point(content_left, y), point(right, y + lh)),
                                m.color,
                            ));
                        }
                    }
                    if *line == cursor_line && sel.is_empty() {
                        window.paint_quad(fill(
                            Bounds::from_corners(point(content_left, y), point(right, y + lh)),
                            style.current_line,
                        ));
                    }
                }
                let x_of = |o: usize| text_x + lay.x_for(&buffer, o);
                let span = |r: &Range<usize>, color: Hsla, window: &mut Window| {
                    for (line, s, _) in &lay.lines {
                        let start = buffer.line_start(*line);
                        let end = start + s.map.len() - 1;
                        if r.end < start || r.start > end || (r.is_empty() && r.start != start) {
                            continue;
                        }
                        let a = r.start.max(start);
                        let b = r.end.min(end);
                        let x0 = x_of(a);
                        let mut x1 = x_of(b);
                        // A selection going on past the line's end takes a little room for the line break.
                        if r.end > end {
                            x1 += lay.char_width * 0.5;
                        }
                        if x1 > x0 {
                            let y = top_of(*line);
                            window.paint_quad(fill(
                                Bounds::from_corners(point(x0, y), point(x1, y + lh)),
                                color,
                            ));
                        }
                    }
                };
                for (i, m) in matches.iter().enumerate() {
                    let c = if Some(i) == current {
                        style.find_current
                    } else {
                        style.find_match
                    };
                    span(m, c, window);
                }
                if !sel.is_empty() {
                    let c = if focused {
                        style.selection
                    } else {
                        style.selection_inactive
                    };
                    span(&sel.range(), c, window);
                }
                // The bracket at the caret and its match, boxed.
                if let Some((a, b)) = bracket {
                    for o in [a, b] {
                        let line = buffer.line_of(o);
                        if lay.lines.iter().any(|(l, _, _)| *l == line) {
                            let x0 = x_of(o);
                            let y = top_of(line);
                            window.paint_quad(
                                outline(
                                    Bounds::new(point(x0, y), size(lay.char_width, lh)),
                                    gpui::rgb(0x888888),
                                    gpui::BorderStyle::Solid,
                                )
                                .background(gpui::rgba(0x0064001a)),
                            );
                        }
                    }
                }
                // Indent guides: one at each level the line is indented past (an empty line takes the smaller of
                // the lines around it).
                let indent_of = |l: usize| -> Option<usize> {
                    let t = buffer.line(l);
                    if t.trim().is_empty() {
                        None
                    } else {
                        Some(shown(edit::leading(&t), lay.tab).text.len())
                    }
                };
                for (line, _, _) in &lay.lines {
                    let cols = indent_of(*line).unwrap_or_else(|| {
                        let up = (0..*line).rev().find_map(indent_of).unwrap_or(0);
                        let down = (*line + 1..count).find_map(indent_of).unwrap_or(0);
                        up.min(down)
                    });
                    let levels = cols.div_ceil(lay.tab);
                    let y = top_of(*line);
                    for level in 0..levels {
                        let x = text_x + lay.char_width * (level * lay.tab) as f32;
                        window.paint_quad(fill(
                            Bounds::new(point(x, y), size(px(1.), lh)),
                            style.indent_guide,
                        ));
                    }
                }
                for (line, _, shaped) in &lay.lines {
                    let _ = shaped.paint(
                        point(text_x, top_of(*line)),
                        lh,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                if caret_on {
                    let p = point(x_of(cursor), top_of(cursor_line));
                    window.paint_quad(fill(Bounds::new(p, size(px(2.), lh)), style.caret));
                }
            });

            // The gutter: the line numbers, right-aligned; the cursor's brighter, a last empty line's dimmed.
            let numbers_w = lay.text_left - style.decorations;
            let last_empty = text.ends_with('\n');
            let first = lay.lines.first().map_or(0, |l| l.0);
            let last = lay.lines.last().map_or(0, |l| l.0 + 1);
            for line in first..last {
                let mut color = if line == cursor_line {
                    style.number_active
                } else {
                    style.number
                };
                if last_empty && line + 1 == count && line != cursor_line {
                    color.a *= 0.4;
                }
                let n = (line + 1).to_string();
                let shaped = window.text_system().shape_line(
                    SharedString::from(n.clone()),
                    style.font_size,
                    &[TextRun {
                        len: n.len(),
                        font: font(style.font_family.clone()),
                        color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                );
                let x = bounds.left() + numbers_w - shaped.width;
                let _ = shaped.paint(
                    point(x, top_of(line)),
                    lh,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }

            // The scrollbar's slider while the mouse is over the editor (Monaco's `auto`).
            if hovered && lay.content.height > bounds.size.height {
                let h = bounds.size.height;
                let thumb = (h * (h / lay.content.height)).max(px(10.));
                let most = lay.content.height - h;
                let y = bounds.top() + (h - thumb) * (lay.scroll.y / most);
                window.paint_quad(fill(
                    Bounds::new(point(bounds.right() - px(10.), y), size(px(10.), thumb)),
                    gpui::rgba(0xffffff14),
                ));
            }
        });
        self.editor.update(cx, |e, _| e.laid_out(lay));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_are_shown_to_the_next_stop() {
        let s = shown("\ta\tb", 4);
        assert_eq!(s.text, "    a   b");
        assert_eq!(s.map, vec![0, 4, 5, 8, 9]);
        let s = shown("é", 4);
        assert_eq!(s.map, vec![0, 0, 2]);
    }
}
