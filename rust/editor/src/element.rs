//! The text of a [`TextInput`]: laid out (wrapped at the field's width in a text area), painted with its selection,
//! marked text and caret, and scrolled to keep the caret in view. What it laid out is kept on the input
//! ([`Layout`]) for the mouse, the up and down motions and the input method's questions.

use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, ContentMask, ElementId, ElementInputHandler, Entity, Font,
    GlobalElementId, Hsla, InspectorElementId, LayoutId, PaintQuad, Pixels, Point, SharedString,
    Size, Style, TextAlign, TextRun, UnderlineStyle, Window, WrappedLine, fill, font, point, px,
    relative, size,
};

use crate::input::TextInput;

/// A line of the text (up to a line break) as laid out.
pub(crate) struct Line {
    /// Where it starts in the displayed text.
    pub start: usize,
    pub len: usize,
    /// Its top, from the top of the text.
    pub y: Pixels,
    pub wrapped: WrappedLine,
}

/// A row on screen: a line, or the part of a line between soft wraps.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Row {
    pub line: usize,
    /// Where it starts and ends in the displayed text (a wrapped row ends where the next starts).
    pub start: usize,
    pub end: usize,
    /// The x of its start in its line's unwrapped layout.
    pub x0: Pixels,
    pub y: Pixels,
}

/// What the last paint laid out, in the displayed text's offsets (a password field shows dots).
pub(crate) struct Layout {
    /// The text's box on the window.
    pub bounds: Bounds<Pixels>,
    pub scroll: Point<Pixels>,
    pub line_height: Pixels,
    pub lines: Vec<Line>,
    pub rows: Vec<Row>,
    /// The size of all the text.
    pub content: Size<Pixels>,
}

impl Layout {
    /// The row the caret at `offset` is drawn on: a soft wrap's offset is at the start of the row after it.
    pub fn row_of(&self, offset: usize) -> usize {
        self.rows
            .iter()
            .rposition(|r| r.start <= offset)
            .unwrap_or(0)
    }

    /// Where the caret at `offset` is drawn, from the top left of the text (its row's top).
    pub fn point_for(&self, offset: usize) -> Point<Pixels> {
        let Some(row) = self.rows.get(self.row_of(offset)) else {
            return point(px(0.), px(0.));
        };
        let line = &self.lines[row.line];
        let local = offset.clamp(line.start, line.start + line.len) - line.start;
        point(
            line.wrapped.unwrapped_layout.x_for_index(local) - row.x0,
            row.y,
        )
    }

    /// The top of the box a browser gives the caret at `offset` (an inline box's `offsetTop`: the line's top and half
    /// its leading), from the top of the text.
    pub fn caret_top(&self, offset: usize, font_size: Pixels) -> Pixels {
        let Some(row) = self.rows.get(self.row_of(offset)) else {
            return px(0.);
        };
        row.y * 2. + self.line_height - self.caret_bottom(offset, font_size)
    }

    /// The bottom of the box a browser gives the caret at `offset` (its font's ascent and descent, centred in the
    /// line), from the top of the text: where a list anchored at the caret starts.
    pub fn caret_bottom(&self, offset: usize, font_size: Pixels) -> Pixels {
        let Some(row) = self.rows.get(self.row_of(offset)) else {
            return self.line_height;
        };
        let layout = &self.lines[row.line].wrapped.unwrapped_layout;
        let mut content = layout.ascent + layout.descent;
        if content <= px(0.) {
            content = font_size * 1.15;
        }
        row.y + (self.line_height + content) / 2.
    }

    /// The offset nearest `p` (from the top left of the text) on row `row`.
    pub fn offset_in_row(&self, row: usize, x: Pixels) -> usize {
        let Some(r) = self.rows.get(row) else {
            return 0;
        };
        let line = &self.lines[r.line];
        let local = line
            .wrapped
            .unwrapped_layout
            .closest_index_for_x(x.max(px(0.)) + r.x0);
        (line.start + local).clamp(r.start, self.row_end(row))
    }

    /// The offset nearest `p`, from the top left of the text.
    pub fn offset_for(&self, p: Point<Pixels>) -> usize {
        if self.rows.is_empty() {
            return 0;
        }
        let row = if p.y < px(0.) {
            0
        } else {
            ((p.y / self.line_height) as usize).min(self.rows.len() - 1)
        };
        self.offset_in_row(row, p.x)
    }

    /// Where the caret goes at the end of row `row`: before the space a soft wrap broke at, so it stays on the row.
    pub fn row_end(&self, row: usize) -> usize {
        let r = self.rows[row];
        let wraps = self.rows.get(row + 1).is_some_and(|n| n.line == r.line);
        if wraps && r.end > r.start {
            let line = &self.lines[r.line];
            let text = &line.wrapped.text;
            let local = r.end - line.start;
            if let Some(ch) = text[..local].chars().next_back() {
                return r.end - ch.len_utf8();
            }
        }
        r.end
    }

    /// The rectangles that show `range` selected, from the top left of the text.
    /// The top and height, within row `row`, of its font's ascent and descent (centred in the line): how tall Chrome
    /// draws a single-line field's selection and caret.
    fn content_area(&self, row: usize, font_size: Pixels) -> (Pixels, Pixels) {
        let mut height = self
            .rows
            .get(row)
            .map(|r| {
                let l = &self.lines[r.line].wrapped.unwrapped_layout;
                l.ascent + l.descent
            })
            .unwrap_or_default();
        if height <= px(0.) {
            height = font_size * 1.15;
        }
        ((self.line_height - height) / 2., height)
    }

    /// `full_line`: as tall as the line (a text area), else as the font (a single-line field).
    pub(crate) fn selection_rects(
        &self,
        range: Range<usize>,
        font_size: Pixels,
        full_line: bool,
    ) -> Vec<Bounds<Pixels>> {
        let mut out = Vec::new();
        if range.is_empty() {
            return out;
        }
        for (i, r) in self.rows.iter().enumerate() {
            if r.end < range.start
                || r.start > range.end
                || (r.start == range.end && r.end > r.start)
            {
                continue;
            }
            let line = &self.lines[r.line];
            let layout = &line.wrapped.unwrapped_layout;
            let x = |o: usize| {
                layout.x_for_index(o.clamp(line.start, line.start + line.len) - line.start) - r.x0
            };
            let start = x(range.start.max(r.start));
            let last_row = self.rows.get(i + 1).is_none_or(|n| n.line != r.line);
            let end = if range.end > r.end || (range.end == r.end && !last_row) {
                // Through the end of the row; past a line break, a space's width more for the break.
                x(r.end) + if last_row { font_size * 0.3 } else { px(0.) }
            } else {
                x(range.end)
            };
            if end > start {
                let (top, height) = if full_line {
                    (px(0.), self.line_height)
                } else {
                    self.content_area(i, font_size)
                };
                out.push(Bounds::from_corners(
                    point(start, r.y + top),
                    point(end, r.y + top + height),
                ));
            }
        }
        out
    }
}

/// Lays out `text` as lines and rows.
fn lay_out(
    text: SharedString,
    runs: &[TextRun],
    font_size: Pixels,
    line_height: Pixels,
    wrap_width: Option<Pixels>,
    window: &mut Window,
) -> (Vec<Line>, Vec<Row>, Size<Pixels>) {
    let shaped = window
        .text_system()
        .shape_text(text, font_size, runs, wrap_width, None)
        .unwrap_or_default();
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    let mut start = 0;
    let mut y = px(0.);
    let mut width = px(0.);
    for (ix, wrapped) in shaped.into_iter().enumerate() {
        let len = wrapped.len();
        let layout = &wrapped.unwrapped_layout;
        width = width.max(layout.width);
        let line_y = y;
        let mut row_start = (start, px(0.));
        for b in wrapped.wrap_boundaries() {
            let glyph = &layout.runs[b.run_ix].glyphs[b.glyph_ix];
            // Glyphs of text that runs right to left go back through it; rows don't.
            let end = (start + glyph.index).max(row_start.0);
            rows.push(Row {
                line: ix,
                start: row_start.0,
                end,
                x0: row_start.1,
                y,
            });
            y += line_height;
            row_start = (end, glyph.position.x);
        }
        rows.push(Row {
            line: ix,
            start: row_start.0,
            end: start + len,
            x0: row_start.1,
            y,
        });
        y += line_height;
        lines.push(Line {
            start,
            len,
            y: line_y,
            wrapped,
        });
        // The line break.
        start += len + 1;
    }
    (lines, rows, size(width, y))
}

/// The text's runs, a mark's in its own colour.
fn marked_runs(len: usize, marks: &[crate::input::Mark], font: &Font, color: Hsla) -> Vec<TextRun> {
    let mut out = Vec::new();
    let mut at = 0;
    let mut sorted: Vec<&crate::input::Mark> = marks
        .iter()
        .filter(|m| m.text.is_some() && m.range.start < m.range.end && m.range.end <= len)
        .collect();
    sorted.sort_by_key(|m| m.range.start);
    for m in sorted {
        if m.range.start < at {
            continue;
        }
        if m.range.start > at {
            out.push(run(m.range.start - at, font, color));
        }
        out.push(run(
            m.range.end - m.range.start,
            font,
            m.text.unwrap_or(color),
        ));
        at = m.range.end;
    }
    if len > at || out.is_empty() {
        out.push(run(len - at, font, color));
    }
    out
}

fn run(len: usize, font: &Font, color: Hsla) -> TextRun {
    TextRun {
        len,
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

/// The element a [`TextInput`] draws its text with.
pub(crate) struct TextElement {
    pub input: Entity<TextInput>,
}

pub(crate) struct Prepainted {
    layout: Option<Layout>,
    placeholder: Vec<Line>,
    selection: Vec<PaintQuad>,
    marks: Vec<PaintQuad>,
    caret: Option<PaintQuad>,
    mask: Bounds<Pixels>,
}

impl gpui::Element for TextElement {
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
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let style = input.style().clone();
        let mut layout_style = Style::default();
        layout_style.size.width = relative(1.).into();
        if !input.multiline() {
            // A field of a set height is filled, its text centred in prepaint as a browser centres it.
            layout_style.size.height = if style.height.is_some() {
                relative(1.).into()
            } else {
                style.line_height.into()
            };
            return (window.request_layout(layout_style, [], cx), ());
        }
        // A text area is as tall as its text (at least `min_lines`), up to its greatest height.
        let text: SharedString = input.display_text().into();
        let font = font(style.font_family.clone());
        let wrap = input.soft_wraps();
        let lh = style.line_height;
        let border = style.border_width() * 2.;
        let most = style
            .max_height
            .map(|h| (h - style.padding.top - style.padding.bottom - border).max(lh));
        let least = lh * style.min_lines.max(1) as f32;
        let font_size = style.font_size;
        let id =
            window.request_measured_layout(layout_style, move |known, available, window, _| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
                let runs = [run(text.len(), &font, Hsla::default())];
                let (_, rows, _) = lay_out(
                    text.clone(),
                    &runs,
                    font_size,
                    lh,
                    width.filter(|_| wrap),
                    window,
                );
                let mut height = (lh * rows.len() as f32).max(least);
                if let Some(most) = most {
                    height = height.min(most);
                }
                // In whole pixels, as a browser's `scrollHeight` (and its box) is.
                size(width.unwrap_or_default(), height.round())
            });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let style = input.style().clone();
        let font = font(style.font_family.clone());
        let lh = style.line_height;
        let multiline = input.multiline();
        // A single line, centred in its field: Chrome puts it at the whole pixel at or below the centre.
        let element = bounds;
        let bounds = if multiline {
            bounds
        } else {
            let top = ((bounds.size.height - lh) / 2.).max(px(0.)).ceil();
            Bounds::new(
                point(bounds.left(), bounds.top() + top),
                size(bounds.size.width, lh),
            )
        };
        let wrap_width = (multiline && input.soft_wraps()).then_some(bounds.size.width);
        let text = input.display_text();
        let selection = input.display_selection();
        let cursor = input.display_cursor();
        let marked = input.display_marked();
        let focused = input.focus_handle_ref().is_focused(window);
        let caret_on =
            focused && input.caret_shown() && selection.is_empty() && !input.is_disabled();
        let mut scroll = input.scroll();
        let autoscroll = input.wants_autoscroll();
        let placeholder_text = input.placeholder_text();

        let color = style.text;
        let marks = input.display_marks();
        let runs: Vec<TextRun> = match &marked {
            Some(m) => [
                run(m.start, &font, color),
                TextRun {
                    underline: Some(UnderlineStyle {
                        color: Some(color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..run(m.end - m.start, &font, color)
                },
                run(text.len() - m.end, &font, color),
            ]
            .into_iter()
            .filter(|r| r.len > 0)
            .collect(),
            None => marked_runs(text.len(), &marks, &font, color),
        };
        let text_len = text.len();
        let (lines, rows, content) =
            lay_out(text.into(), &runs, style.font_size, lh, wrap_width, window);
        let placeholder = if text_len == 0 && !placeholder_text.is_empty() {
            let runs = [run(placeholder_text.len(), &font, style.placeholder)];
            lay_out(
                placeholder_text,
                &runs,
                style.font_size,
                lh,
                wrap_width,
                window,
            )
            .0
        } else {
            Vec::new()
        };
        let mut layout = Layout {
            bounds,
            scroll,
            line_height: lh,
            lines,
            rows,
            content,
        };

        // Scrolled to keep the caret in view, and never past the text.
        let caret_width = px(1.);
        let caret = layout.point_for(cursor);
        if autoscroll {
            if wrap_width.is_none() {
                if caret.x < scroll.x {
                    scroll.x = caret.x;
                } else if caret.x + caret_width > scroll.x + bounds.size.width {
                    scroll.x = caret.x + caret_width - bounds.size.width;
                }
            }
            if caret.y < scroll.y {
                scroll.y = caret.y;
            } else if caret.y + lh > scroll.y + bounds.size.height {
                scroll.y = caret.y + lh - bounds.size.height;
            }
        }
        let most = point(
            (content.width + caret_width - bounds.size.width).max(px(0.)),
            (content.height - bounds.size.height).max(px(0.)),
        );
        scroll.x = if wrap_width.is_some() {
            px(0.)
        } else {
            scroll.x.clamp(px(0.), most.x)
        };
        scroll.y = scroll.y.clamp(px(0.), most.y);
        layout.scroll = scroll;

        let origin = bounds.origin - scroll;
        // The marks' boxes: their background, and the ring a pixel outside it.
        let mark_quads: Vec<PaintQuad> = marks
            .iter()
            .flat_map(|m| {
                layout
                    .selection_rects(m.range.clone(), style.font_size, false)
                    .into_iter()
                    .flat_map(|r| {
                        let r = r + origin;
                        let ring = m.ring.map(|ring| {
                            gpui::quad(
                                r.dilate(px(1.)),
                                px(4.),
                                gpui::transparent_black(),
                                px(1.),
                                ring,
                                gpui::BorderStyle::Solid,
                            )
                        });
                        let bg = m.background.map(|bg| fill(r, bg).corner_radii(px(3.)));
                        ring.into_iter().chain(bg)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let selection_quads = layout
            .selection_rects(selection, style.font_size, multiline)
            .into_iter()
            .map(|r| fill(r + origin, style.selection))
            .collect();
        let (caret_top, caret_height) = if multiline {
            (px(0.), lh)
        } else {
            layout.content_area(0, style.font_size)
        };
        let caret = caret_on.then(|| {
            fill(
                Bounds::new(
                    caret + origin + point(px(0.), caret_top),
                    size(caret_width, caret_height),
                ),
                style.caret,
            )
        });
        // Clipped as a browser clips a field's text: a text area's at its padding's edge, an input's inside its padding
        // (with room for the caret at its end).
        let pad = style.padding;
        let (left, right) = if multiline {
            (pad.left, pad.right)
        } else {
            (px(0.), caret_width.min(pad.right))
        };
        let mask = Bounds::from_corners(
            point(element.left() - left, element.top() - pad.top),
            point(element.right() + right, element.bottom() + pad.bottom),
        );
        Prepainted {
            layout: Some(layout),
            placeholder,
            selection: selection_quads,
            marks: mark_quads,
            caret,
            mask,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let input = self.input.read(cx);
        let focus = input.focus_handle_ref().clone();
        if !input.is_disabled() {
            window.handle_input(
                &focus,
                ElementInputHandler::new(bounds, self.input.clone()),
                cx,
            );
        }
        let Some(layout) = prepaint.layout.take() else {
            return;
        };
        let origin = layout.bounds.origin - layout.scroll;
        let height = layout.bounds.size.height;
        let lh = layout.line_height;
        window.with_content_mask(
            Some(ContentMask {
                bounds: prepaint.mask,
            }),
            |window| {
                for quad in prepaint.marks.drain(..) {
                    window.paint_quad(quad);
                }
                let over = self.input.read(cx).style().selection_over_text;
                if !over {
                    for quad in prepaint.selection.drain(..) {
                        window.paint_quad(quad);
                    }
                }
                let visible = |line: &Line| {
                    let top = line.y - layout.scroll.y;
                    let lines = lh * (line.wrapped.wrap_boundaries().len() + 1) as f32;
                    top + lines >= px(0.) && top <= height
                };
                for line in prepaint
                    .placeholder
                    .iter()
                    .chain(&layout.lines)
                    .filter(|l| visible(l))
                {
                    let _ = line.wrapped.paint(
                        point(origin.x, origin.y + line.y),
                        lh,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                for quad in prepaint.selection.drain(..) {
                    window.paint_quad(quad);
                }
                if let Some(caret) = prepaint.caret.take() {
                    window.paint_quad(caret);
                }
            },
        );
        self.input.update(cx, |input, _| input.laid_out(layout));
    }
}
