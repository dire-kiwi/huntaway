//! A block of inline content laid out and painted as a browser does it: runs of text in several fonts and sizes on one
//! baseline (a paragraph's 14px text with 12px inline code and a 10.5px footnote number), inline code's padded and
//! rounded background, underlines and strike-throughs, checkboxes and icons, white space collapsed (or kept, in code),
//! lines broken at spaces and after a hyphen after a letter. GPUI's own text element has one size per element and no
//! inline boxes, so this one does the line breaking itself, on lines GPUI shapes.
//!
//! Where each paragraph was painted goes to a [`Geometry`], which the Markdown view hit-tests for selection and links.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, Corners, Font, FontStyle, FontWeight, Hsla, PathBuilder, Pixels, Point,
    ShapedLine, SharedString, TextAlign, TextRun, Window, fill, point, px, size,
};

/// How a run of text looks.
#[derive(Debug, Clone, PartialEq)]
pub struct RunStyle {
    pub family: SharedString,
    pub weight: FontWeight,
    pub italic: bool,
    /// Font size, in pixels.
    pub size: f32,
    pub color: Hsla,
    pub underline: bool,
    pub strike: bool,
    /// Inline code: a background, padded by `CODE_PAD_X` on each side.
    pub code: Option<Hsla>,
    /// How far its baseline is raised (a footnote number).
    pub raise: f32,
    /// The link it is part of, as an index into the view's links.
    pub link: Option<usize>,
}

impl RunStyle {
    pub fn font(&self) -> Font {
        Font {
            family: self.family.clone(),
            weight: self.weight,
            style: if self.italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..gpui::font(self.family.clone())
        }
    }
}

/// The padding either side of inline code (Tailwind's `px-1`) and above and below its text (`py-0.5`).
pub const CODE_PAD_X: f32 = 4.;
pub const CODE_PAD_Y: f32 = 2.;
const CODE_RADIUS: f32 = 4.;

/// What a block of inline content is made of.
#[derive(Debug, Clone, PartialEq)]
pub enum Atom {
    Text(String, RunStyle),
    /// `<br>`.
    Break,
    /// A task list item's checkbox (13px, on the baseline).
    Checkbox(bool),
    /// An icon (an SVG asset) of `size` pixels, drawn in `color`, with `gap` after it, its bottom `drop` below the
    /// baseline: DocLink's book.
    Icon {
        path: SharedString,
        size: f32,
        gap: f32,
        drop: f32,
        style: RunStyle,
    },
}

/// A block of inline content: its atoms, and the font and line height its lines have (CSS's strut).
#[derive(Debug, Clone, PartialEq)]
pub struct Paragraph {
    pub atoms: Vec<Atom>,
    pub font: Font,
    pub size: f32,
    pub line_height: f32,
    pub align: TextAlign,
    /// `white-space: pre`: spaces and line breaks kept, tabs to every 4 columns, no wrapping.
    pub pre: bool,
    /// The selectable text (white space collapsed as shown), and where each atom's text is in it.
    pub text: String,
    spans: Vec<Range<usize>>,
}

impl Paragraph {
    pub fn new(
        atoms: Vec<Atom>,
        font: Font,
        size: f32,
        line_height: f32,
        align: TextAlign,
        pre: bool,
    ) -> Self {
        let (atoms, text, spans) = if pre {
            let mut text = String::new();
            let spans = atoms
                .iter()
                .map(|a| {
                    let start = text.len();
                    if let Atom::Text(t, _) = a {
                        text.push_str(t);
                    }
                    start..text.len()
                })
                .collect();
            (atoms, text, spans)
        } else {
            collapse(atoms)
        };
        Paragraph {
            atoms,
            font,
            size,
            line_height,
            align,
            pre,
            text,
            spans,
        }
    }

    /// Whether there's nothing to show (an empty paragraph has no height).
    pub fn is_empty(&self) -> bool {
        self.atoms.is_empty()
    }

    /// Its text in runs of one colour each, in order (highlighted code's spans).
    pub fn color_runs(&self) -> Vec<(Hsla, &str)> {
        let mut out: Vec<(Hsla, Range<usize>)> = Vec::new();
        for (atom, span) in self.atoms.iter().zip(&self.spans) {
            let Atom::Text(_, style) = atom else { continue };
            match out.last_mut() {
                Some((c, r)) if *c == style.color && r.end == span.start => r.end = span.end,
                _ => out.push((style.color, span.clone())),
            }
        }
        out.into_iter()
            .filter_map(|(c, r)| Some((c, self.text.get(r)?)))
            .filter(|(_, t)| !t.is_empty())
            .collect()
    }

    /// Its text in runs of one link each (or of none), in order: what the accessibility tree has of it.
    pub fn segments(&self) -> Vec<(Option<usize>, &str)> {
        let mut out: Vec<(Option<usize>, Range<usize>)> = Vec::new();
        let mut at = 0;
        for (atom, span) in self.atoms.iter().zip(&self.spans) {
            let link = match atom {
                Atom::Text(_, style) | Atom::Icon { style, .. } => style.link,
                _ => None,
            };
            let end = span.end.max(at);
            match out.last_mut() {
                Some((l, r)) if *l == link => r.end = end,
                _ if end > at || link.is_some() => out.push((link, at..end)),
                _ => {}
            }
            at = end;
        }
        if at < self.text.len() {
            match out.last_mut() {
                Some((None, r)) => r.end = self.text.len(),
                _ => out.push((None, at..self.text.len())),
            }
        }
        out.into_iter()
            .filter_map(|(l, r)| Some((l, self.text.get(r)?)))
            .collect()
    }
}

/// White space collapsed as CSS's `white-space: normal` does: line breaks and tabs are spaces, a run of spaces is one,
/// and none starts a line after a break or ends one before it. Atoms left with no text are dropped.
fn collapse(atoms: Vec<Atom>) -> (Vec<Atom>, String, Vec<Range<usize>>) {
    let mut out: Vec<Atom> = Vec::new();
    // Whether the text so far ends in a space (or is at a line's start, where a space is dropped).
    let mut after_space = true;
    for atom in atoms {
        match atom {
            Atom::Text(t, style) => {
                let mut s = String::with_capacity(t.len());
                for c in t.chars() {
                    let c = if matches!(c, '\n' | '\t' | '\r') {
                        ' '
                    } else {
                        c
                    };
                    if c == ' ' {
                        if after_space {
                            continue;
                        }
                        after_space = true;
                    } else {
                        after_space = false;
                    }
                    s.push(c);
                }
                if !s.is_empty() {
                    out.push(Atom::Text(s, style));
                }
            }
            Atom::Break => {
                trim_end(&mut out);
                out.push(Atom::Break);
                after_space = true;
            }
            other => {
                out.push(other);
                after_space = false;
            }
        }
    }
    trim_end(&mut out);
    let mut text = String::new();
    let spans = out
        .iter()
        .map(|a| {
            let start = text.len();
            match a {
                Atom::Text(t, _) => text.push_str(t),
                Atom::Break => text.push('\n'),
                _ => {}
            }
            start..text.len()
        })
        .collect();
    (out, text, spans)
}

fn trim_end(atoms: &mut Vec<Atom>) {
    while let Some(Atom::Text(t, _)) = atoms.last_mut() {
        let trimmed = t.trim_end_matches(' ').len();
        if trimmed == 0 {
            atoms.pop();
        } else {
            t.truncate(trimmed);
            break;
        }
    }
}

/// A piece of a laid-out line.
#[derive(Debug, Clone)]
pub struct Frag {
    pub x: f32,
    pub width: f32,
    /// Its part of the paragraph's text.
    pub range: Range<usize>,
    pub kind: FragKind,
}

#[derive(Debug, Clone)]
pub enum FragKind {
    Text {
        line: Box<ShapedLine>,
        style: RunStyle,
        ascent: f32,
        descent: f32,
    },
    /// A tab's advance in code.
    Space,
    Checkbox(bool),
    Icon {
        path: SharedString,
        size: f32,
        drop: f32,
        style: RunStyle,
    },
}

#[derive(Debug, Clone)]
pub struct Line {
    pub top: f32,
    pub baseline: f32,
    /// Where its ink ends (spaces at its end hang past it).
    pub width: f32,
    pub frags: Vec<Frag>,
    /// Where it starts and ends in the paragraph's text.
    pub range: Range<usize>,
}

/// A paragraph laid out at a width.
#[derive(Debug, Clone)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    /// The widest line (the content's own width).
    pub content_width: f32,
    pub lines: Vec<Line>,
    pub line_height: f32,
    /// Inline code's backgrounds: x from, x to, the line, the colour.
    pub code_boxes: Vec<(f32, f32, usize, Hsla, f32, f32)>,
}

/// A paragraph's text shaped once per run, and the pieces its lines are cut from.
struct Shaped {
    /// Per atom: its shaped text (text atoms only).
    lines: Vec<Option<ShapedLine>>,
}

fn shape(p: &Paragraph, window: &Window) -> Shaped {
    let ts = window.text_system();
    let lines = p
        .atoms
        .iter()
        .map(|a| match a {
            Atom::Text(t, style) if !t.is_empty() => {
                // Tabs are advanced by hand (`pre`); shaped as spaces so the indices stay.
                let shown: String = t
                    .chars()
                    .map(|c| if matches!(c, '\t' | '\n') { ' ' } else { c })
                    .collect();
                let run = TextRun {
                    len: shown.len(),
                    font: style.font(),
                    color: style.color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                Some(ts.shape_line(shown.into(), px(style.size), &[run], None))
            }
            _ => None,
        })
        .collect();
    Shaped { lines }
}

fn f(p: Pixels) -> f32 {
    p.as_f32()
}

/// A break opportunity's kind, for the greedy line filler.
struct Piece {
    atom: usize,
    /// Byte range within the atom's text (empty for a non-text atom).
    range: Range<usize>,
    width: f32,
    /// A space: hangs at a line's end rather than wrapping.
    space: bool,
    /// A line may break after it.
    break_after: bool,
    /// A forced break (`<br>` or a newline in code).
    hard: bool,
    /// Inline code's padding before (the code's start) and after (its end).
    pad_before: f32,
    pad_after: f32,
}

fn pieces(p: &Paragraph, shaped: &Shaped, space_width: f32) -> Vec<Piece> {
    let mut out = Vec::new();
    for (i, atom) in p.atoms.iter().enumerate() {
        match atom {
            Atom::Text(t, style) => {
                let Some(line) = &shaped.lines[i] else {
                    continue;
                };
                let x = |ix: usize| f(line.x_for_index(ix));
                let pad = if style.code.is_some() { CODE_PAD_X } else { 0. };
                let bytes = t.as_bytes();
                let mut start = 0;
                let n = out.len();
                let mut j = 0;
                while j < bytes.len() {
                    let c = bytes[j];
                    if p.pre && (c == b'\n' || c == b'\t') {
                        if j > start {
                            out.push(text_piece(i, start..j, x(j) - x(start), false));
                        }
                        if c == b'\n' {
                            out.push(Piece {
                                atom: i,
                                range: j..j + 1,
                                width: 0.,
                                space: false,
                                break_after: true,
                                hard: true,
                                pad_before: 0.,
                                pad_after: 0.,
                            });
                        } else {
                            // To the next tab stop: four spaces' width.
                            let at: f32 = out
                                .iter()
                                .rev()
                                .take_while(|p: &&Piece| !p.hard)
                                .map(|p| p.width)
                                .sum();
                            let stop = space_width * 4.;
                            let width = ((at / stop).floor() + 1.) * stop - at;
                            out.push(Piece {
                                atom: i,
                                range: j..j + 1,
                                width,
                                space: false,
                                break_after: false,
                                hard: false,
                                pad_before: 0.,
                                pad_after: 0.,
                            });
                        }
                        j += 1;
                        start = j;
                        continue;
                    }
                    if !p.pre && c == b' ' {
                        if j > start {
                            out.push(text_piece(i, start..j, x(j) - x(start), false));
                        }
                        let prev = t[..j].chars().next_back();
                        let next = t[j + 1..].chars().next();
                        let kern = space_kerning(style, prev, next);
                        let mut piece = text_piece(i, j..j + 1, x(j + 1) - x(j) + kern, true);
                        piece.space = true;
                        out.push(piece);
                        j += 1;
                        start = j;
                        continue;
                    }
                    // A hyphen after a letter or a digit, before a letter or a digit: a break after it (Chromium
                    // breaks a path's `857c-3199` and `81c0-5949` there too; after a space it's a minus sign).
                    if !p.pre
                        && c == b'-'
                        && j > 0
                        && bytes[j - 1].is_ascii_alphanumeric()
                        && bytes.get(j + 1).is_some_and(|b| b.is_ascii_alphanumeric())
                    {
                        out.push(text_piece(i, start..j + 1, x(j + 1) - x(start), true));
                        j += 1;
                        start = j;
                        continue;
                    }
                    j += 1;
                }
                if start < bytes.len() {
                    out.push(text_piece(
                        i,
                        start..bytes.len(),
                        x(bytes.len()) - x(start),
                        false,
                    ));
                }
                if pad > 0. && out.len() > n {
                    out[n].pad_before = pad;
                    out.last_mut().unwrap().pad_after = pad;
                }
            }
            Atom::Break => out.push(Piece {
                atom: i,
                range: 0..0,
                width: 0.,
                space: false,
                break_after: true,
                hard: true,
                pad_before: 0.,
                pad_after: 0.,
            }),
            Atom::Checkbox(_) => out.push(Piece {
                atom: i,
                range: 0..0,
                width: 13.,
                space: false,
                break_after: false,
                hard: false,
                pad_before: 0.,
                pad_after: 0.,
            }),
            Atom::Icon { size, gap, .. } => out.push(Piece {
                atom: i,
                range: 0..0,
                width: size + gap,
                space: false,
                break_after: false,
                hard: false,
                pad_before: 0.,
                pad_after: 0.,
            }),
        }
    }
    out
}

/// The sans's kerning between a space and the letters beside it, in its units (2048 an em), from each face's `kern`
/// table: the browser shapes a run of text whole, kerning `A` and a space, where GPUI's shaper (cosmic-text) shapes each
/// word on its own. Checked against the fonts by `space_kerning_is_the_fonts`.
const SPACE_KERNING: [&[(char, char, i16)]; 4] = [
    // Regular.
    &[
        ('A', ' ', -113),
        (' ', 'A', -113),
        ('L', ' ', -76),
        ('P', ' ', -37),
        ('T', ' ', -37),
        (' ', 'T', -37),
        ('Y', ' ', -37),
        (' ', 'Y', -37),
        ('\u{2019}', ' ', -76),
    ],
    // Bold.
    &[
        ('A', ' ', -76),
        (' ', 'A', -76),
        ('L', ' ', -37),
        ('P', ' ', -37),
        ('Y', ' ', -37),
        (' ', 'Y', -37),
        ('\u{2019}', ' ', -113),
    ],
    // Italic.
    &[
        ('A', ' ', -76),
        (' ', 'A', -76),
        ('F', ' ', -37),
        ('L', ' ', -37),
        ('P', ' ', -76),
        ('Y', ' ', -37),
        (' ', 'Y', -37),
        ('\u{2019}', ' ', -113),
    ],
    // Bold italic.
    &[
        ('A', ' ', -76),
        (' ', 'A', -76),
        ('L', ' ', -37),
        ('P', ' ', -76),
        ('Y', ' ', -37),
        (' ', 'Y', -37),
        ('\u{2019}', ' ', -76),
    ],
];

/// How much a space between `prev` and `next` in `style` is kerned, in pixels.
fn space_kerning(style: &RunStyle, prev: Option<char>, next: Option<char>) -> f32 {
    if style.family.as_ref() != crate::style::SANS {
        return 0.;
    }
    let face = usize::from(style.weight.0 >= 600.) + 2 * usize::from(style.italic);
    let pairs = SPACE_KERNING[face];
    let units: i16 = pairs
        .iter()
        .filter(|(a, b, _)| (Some(*a) == prev && *b == ' ') || (*a == ' ' && Some(*b) == next))
        .map(|(_, _, v)| v)
        .sum();
    f32::from(units) * style.size / 2048.
}

fn text_piece(atom: usize, range: Range<usize>, width: f32, break_after: bool) -> Piece {
    Piece {
        atom,
        range,
        width,
        space: false,
        break_after,
        hard: false,
        pad_before: 0.,
        pad_after: 0.,
    }
}

/// Lays `p` out at `width` (`None`: on one line per hard break, as wide as it is).
pub fn layout(p: &Paragraph, width: Option<f32>, window: &Window) -> Layout {
    let shaped = shape(p, window);
    let ts = window.text_system();
    let font_id = ts.resolve_font(&p.font);
    let ascent = f(ts.ascent(font_id, px(p.size)));
    let descent = f(ts.descent(font_id, px(p.size))).abs();
    let space_width = {
        let l = ts.shape_line(
            " ".into(),
            px(p.size),
            &[TextRun {
                len: 1,
                font: p.font.clone(),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        f(l.width)
    };
    let pieces = pieces(p, &shaped, space_width);
    let wrap = if p.pre { None } else { width };

    // Greedy: the pieces up to each break opportunity (a "word") go on the line if they fit.
    let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
    let mut row_width = 0.;
    // Width of the trailing spaces of the row (they hang).
    let mut hanging = 0.;
    let mut i = 0;
    while i < pieces.len() {
        // The word: pieces up to and including the next break opportunity.
        let mut j = i;
        while j < pieces.len() && !pieces[j].break_after && !pieces[j].hard {
            j += 1;
        }
        let end = (j + 1).min(pieces.len());
        let word = i..end;
        let word_width: f32 = pieces[word.clone()]
            .iter()
            .filter(|p| !p.space && !p.hard)
            .map(|p| p.width + p.pad_before + p.pad_after)
            .sum();
        let space_width: f32 = pieces[word.clone()]
            .iter()
            .filter(|p| p.space)
            .map(|p| p.width + p.pad_before + p.pad_after)
            .sum();
        let row = rows.last_mut().unwrap();
        if let Some(w) = wrap
            && !row.is_empty()
            && row_width + hanging + word_width > w + 0.01
        {
            rows.push(Vec::new());
            row_width = 0.;
            hanging = 0.;
        }
        let row = rows.last_mut().unwrap();
        for k in word.clone() {
            if pieces[k].space && row.is_empty() && !p.pre {
                continue;
            }
            row.push(k);
        }
        row_width += hanging + word_width;
        hanging = space_width;
        if pieces[end - 1].hard {
            rows.push(Vec::new());
            row_width = 0.;
            hanging = 0.;
        }
        i = end;
    }
    if rows.len() > 1 && rows.last().is_some_and(|r| r.is_empty()) && !p.pre {
        rows.pop();
    }

    let lh = crate::block::lu(p.line_height);
    // Chromium's: the font's ascent and descent rounded to whole pixels, and the half-leading above them floored, so
    // a line's baseline is a whole number of pixels below its top.
    let (ascent, descent) = (ascent.round(), descent.round());
    let half_leading = ((lh - (ascent + descent)) / 2.).floor();
    let mut lines = Vec::with_capacity(rows.len());
    let mut code_boxes = Vec::new();
    let mut content_width: f32 = 0.;
    for (n, row) in rows.iter().enumerate() {
        let top = n as f32 * lh;
        let baseline = top + half_leading + ascent;
        let mut x = 0.;
        let mut frags = Vec::new();
        let mut code_start: Option<(f32, Hsla, f32, f32)> = None;
        // Where the line's ink ends: spaces at its end hang past it.
        let mut end = 0.;
        for &k in row {
            let piece = &pieces[k];
            let at = p.spans[piece.atom].start;
            if piece.hard {
                continue;
            }
            match &p.atoms[piece.atom] {
                Atom::Text(_, style) => {
                    if piece.pad_before > 0. {
                        let fid = ts.resolve_font(&style.font());
                        let a = f(ts.ascent(fid, px(style.size))).round();
                        let d = f(ts.descent(fid, px(style.size))).abs().round();
                        code_start = Some((x, style.code.unwrap_or_default(), a, d));
                        x += piece.pad_before;
                    }
                    let line = shaped.lines[piece.atom].as_ref().unwrap();
                    let is_tab = p.pre
                        && p.atoms_text(piece.atom).as_bytes()[piece.range.start] == b'\t'
                        && piece.range.len() == 1;
                    if is_tab {
                        frags.push(Frag {
                            x,
                            width: piece.width,
                            range: at + piece.range.start..at + piece.range.end,
                            kind: FragKind::Space,
                        });
                    } else {
                        let (_, rest) = line.split_at(piece.range.start);
                        let (part, _) = rest.split_at(piece.range.len());
                        let a = f(part.ascent);
                        let d = f(part.descent);
                        frags.push(Frag {
                            x,
                            width: piece.width,
                            range: at + piece.range.start..at + piece.range.end,
                            kind: FragKind::Text {
                                line: Box::new(part),
                                style: style.clone(),
                                ascent: a,
                                descent: d,
                            },
                        });
                    }
                    x += piece.width;
                    if piece.pad_after > 0. {
                        x += piece.pad_after;
                        if let Some((x0, color, a, d)) = code_start.take() {
                            code_boxes.push((x0, x, n, color, a, d));
                        }
                    }
                    if !piece.space || p.pre {
                        end = x;
                    }
                }
                Atom::Checkbox(done) => {
                    frags.push(Frag {
                        x,
                        width: 13.,
                        range: at..at,
                        kind: FragKind::Checkbox(*done),
                    });
                    x += 13.;
                    end = x;
                }
                Atom::Icon {
                    path,
                    size,
                    gap,
                    drop,
                    style,
                } => {
                    frags.push(Frag {
                        x,
                        width: *size,
                        range: at..at,
                        kind: FragKind::Icon {
                            path: path.clone(),
                            size: *size,
                            drop: *drop,
                            style: style.clone(),
                        },
                    });
                    x += size + gap;
                    end = x;
                }
                Atom::Break => {}
            }
        }
        // Code that wraps: its box ends where the line does.
        if let Some((x0, color, a, d)) = code_start {
            code_boxes.push((x0, x, n, color, a, d));
        }
        content_width = content_width.max(end);
        let range = match (frags.first(), frags.last()) {
            (Some(a), Some(b)) => a.range.start..b.range.end,
            _ => {
                let at = row.first().map_or(p.text.len(), |&k| {
                    p.spans[pieces[k].atom].start + pieces[k].range.start
                });
                at..at
            }
        };
        lines.push(Line {
            top,
            baseline,
            width: end,
            frags,
            range,
        });
    }
    // Aligned lines move by what's left of the width.
    if let Some(w) = width
        && p.align != TextAlign::Left
    {
        for (n, line) in lines.iter_mut().enumerate() {
            let shift = match p.align {
                TextAlign::Center => (w - line.width) / 2.,
                TextAlign::Right => w - line.width,
                TextAlign::Left => 0.,
            };
            for fr in &mut line.frags {
                fr.x += shift;
            }
            for b in code_boxes.iter_mut().filter(|b| b.2 == n) {
                b.0 += shift;
                b.1 += shift;
            }
        }
    }
    let height = if p.atoms.is_empty() {
        0.
    } else {
        lines.len() as f32 * lh
    };
    Layout {
        width: width.unwrap_or(content_width),
        height,
        content_width,
        lines,
        line_height: lh,
        code_boxes,
    }
}

impl Paragraph {
    fn atoms_text(&self, atom: usize) -> &str {
        match &self.atoms[atom] {
            Atom::Text(t, _) => t,
            _ => "",
        }
    }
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
                    return fr.range.start;
                }
                return match &fr.kind {
                    FragKind::Text { line: shaped, .. } => {
                        fr.range.start + shaped.closest_index_for_x(px(x - fr.x))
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
                    let dx = match &fr.kind {
                        FragKind::Text { line, .. } => f(line.x_for_index(index - fr.range.start)),
                        _ if index > fr.range.start => fr.width,
                        _ => 0.,
                    };
                    return Some((n, fr.x + dx));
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

#[cfg(test)]
mod tests {
    use super::*;

    /// SPACE_KERNING is each face's `kern` table's pairs of a space and a Latin letter or punctuation.
    #[test]
    fn space_kerning_is_the_fonts() {
        let faces = [
            include_bytes!("../../widgets/assets/fonts/LiberationSans-Regular.ttf").as_slice(),
            include_bytes!("../../widgets/assets/fonts/LiberationSans-Bold.ttf"),
            include_bytes!("../assets/fonts/LiberationSans-Italic.ttf"),
            include_bytes!("../assets/fonts/LiberationSans-BoldItalic.ttf"),
        ];
        for (n, data) in faces.iter().enumerate() {
            let face = ttf_parser::Face::parse(data, 0).unwrap();
            let space = face.glyph_index(' ').unwrap();
            let mut pairs = Vec::new();
            for st in face.tables().kern.unwrap().subtables {
                for c in (33u32..0x2030).filter_map(char::from_u32) {
                    if ('\u{370}'..'\u{2000}').contains(&c) {
                        continue;
                    }
                    let Some(g) = face.glyph_index(c) else {
                        continue;
                    };
                    if let Some(v) = st.glyphs_kerning(g, space) {
                        pairs.push((c, ' ', v));
                    }
                    if let Some(v) = st.glyphs_kerning(space, g) {
                        pairs.push((' ', c, v));
                    }
                }
            }
            let mut want = SPACE_KERNING[n].to_vec();
            want.sort();
            pairs.sort();
            assert_eq!(pairs, want, "face {n}");
        }
    }

    #[test]
    fn white_space_collapses_as_in_a_browser() {
        let style = RunStyle {
            family: "x".into(),
            weight: FontWeight::NORMAL,
            italic: false,
            size: 14.,
            color: Hsla::default(),
            underline: false,
            strike: false,
            code: None,
            raise: 0.,
            link: None,
        };
        let t = |s: &str| Atom::Text(s.into(), style.clone());
        let (_, text, _) = collapse(vec![t("  a\n b  "), t(" c"), Atom::Break, t(" d  ")]);
        assert_eq!(text, "a b c\nd");
    }
}
