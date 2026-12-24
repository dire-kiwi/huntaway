//! A terminal's screen: `alacritty_terminal` reads what the shell writes, and this makes the rows of a Rune [`rune::grid`]
//! of it, in the colours of the web board's terminal (`THEME` in apps/web/src/components/task/Terminal.tsx).

use std::cell::RefCell;
use std::rc::Rc;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color as Ink, CursorShape, NamedColor, Processor, Rgb};
use rune::tok::TextStyle;
use rune::{Color, GridRow, Shape, Span, TextDecoration};

const SCROLLBACK: usize = 1000;
/// The least contrast between a letter and what is behind it (xterm's `minimumContrastRatio`).
const CONTRAST: f32 = 4.5;
pub const BACK: u32 = 0x0b_0b0e;
const FRONT: u32 = 0xe6_e6ec;
const CURSOR: u32 = 0xc4_c4f8;
const SELECTED: u32 = 0x7c_7cf8;
const ANSI: [u32; 16] = [
    0x1c_1c25, 0xf8_7171, 0x4a_de80, 0xfa_cc15, 0x60_a5fa, 0xc0_84fc, 0x22_d3ee, 0xd4_d4dc, 0x6b_6b7b, 0xfc_a5a5, 0x86_efac, 0xfd_e68a, 0x93_c5fd, 0xd8_b4fe,
    0x67_e8f9, 0xf4_f4f8,
];

/// Columns and rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.cols)
    }
}

/// What the program says besides its text, until it is taken.
#[derive(Clone, Default)]
struct Ears(Rc<RefCell<Vec<Event>>>);

impl EventListener for Ears {
    fn send_event(&self, event: Event) {
        self.0.borrow_mut().push(event);
    }
}

/// What came of what the program wrote.
#[derive(Default)]
pub struct Came {
    /// Answers to its questions, for it to read.
    pub back: Vec<u8>,
    /// What it put on the clipboard.
    pub copied: Option<String>,
}

/// A line under or through the text.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Rule {
    Under,
    Double,
    Curl,
    Dots,
    Dashes,
    Strike,
}

/// How a run of a row's letters looks.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    ink: Color,
    bold: bool,
    italic: bool,
}

/// All that decides how a row is drawn: one that is the same keeps its shaped text.
#[derive(Clone, PartialEq, Default)]
struct Drawn {
    text: String,
    looks: Vec<(u16, u16, Look)>,
    /// Characters that keep to their own columns: wide ones, and those another font may have.
    pins: Vec<(u16, u16, String, Look)>,
    fills: Vec<(u16, u16, Color)>,
    rules: Vec<(u16, u16, Rule, Color)>,
    /// A cursor that isn't a block, by its column and how wide its cell is.
    cursor: Option<(u16, u16, CursorShape)>,
    wraps: bool,
}

/// How a terminal's letters are set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub size: f32,
    pub cell: (f32, f32),
}

impl Face {
    fn style(self, bold: bool) -> TextStyle {
        TextStyle::new(self.size, if bold { 650.0 } else { 400.0 }).lh(self.cell.1).mono()
    }
}

pub struct Screen {
    term: Term<Ears>,
    ears: Ears,
    parser: Processor,
    size: Size,
    face: Face,
    rows: Vec<(Drawn, Rc<GridRow>)>,
    /// The cells of the link under the pointer.
    link: Option<(Point, Point)>,
}

fn rgb(c: Rgb) -> Color {
    Color::srgb_u8(c.r, c.g, c.b)
}

fn parts(of: u32) -> Rgb {
    Rgb { r: (of >> 16) as u8, g: (of >> 8) as u8, b: of as u8 }
}

/// The colour `index` has when the program didn't give it another: the theme's 16, the cube, the greys, and the ground's.
fn plain(index: usize) -> Rgb {
    let step = |n: usize| if n == 0 { 0 } else { (55 + 40 * n) as u8 };
    match index {
        0..=15 => parts(ANSI[index]),
        16..=231 => {
            let n = index - 16;
            Rgb { r: step(n / 36), g: step(n / 6 % 6), b: step(n % 6) }
        }
        232..=255 => {
            let grey = (8 + 10 * (index - 232)) as u8;
            Rgb { r: grey, g: grey, b: grey }
        }
        _ if index == NamedColor::Background as usize => parts(BACK),
        _ if index == NamedColor::Cursor as usize => parts(CURSOR),
        _ if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&index) => parts(ANSI[index - NamedColor::DimBlack as usize]),
        _ => parts(FRONT),
    }
}

fn color(ink: Ink, colors: &Colors, bright: bool) -> Color {
    let index = match ink {
        Ink::Spec(c) => return rgb(c),
        Ink::Indexed(n) => usize::from(n),
        Ink::Named(name) => name as usize,
    };
    // Bold text in one of the first eight colours has its bright one, as in xterm.
    let index = if bright && index < 8 { index + 8 } else { index };
    rgb(colors[index].unwrap_or_else(|| plain(index)))
}

fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (a.luminance() + 0.05, b.luminance() + 0.05);
    if a > b { a / b } else { b / a }
}

/// `ink`, moved towards white or black until it can be read on `back`.
fn readable(ink: Color, back: Color, least: f32) -> Color {
    if contrast(ink, back) >= least {
        return ink;
    }
    let to = |end: Color| (1..=10).map(|step| crate::theme::tint(ink, end, step as f32 / 10.0)).find(|c| contrast(*c, back) >= least);
    let lighter = back.luminance() < 0.18;
    let (first, second) = if lighter { (Color::WHITE, Color::BLACK) } else { (Color::BLACK, Color::WHITE) };
    to(first).or_else(|| to(second)).unwrap_or(first)
}

/// Lines and blocks that touch their neighbours keep the colour they were given.
fn is_drawing(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}' | '\u{e0a0}'..='\u{e0d7}')
}

/// Adds `what` of a column to the run before it, when that is the same.
fn run<T: PartialEq>(runs: &mut Vec<(u16, u16, T)>, col: u16, width: u16, what: T) {
    match runs.last_mut() {
        Some((_, end, last)) if *end == col && *last == what => *end = col + width,
        _ => runs.push((col, col + width, what)),
    }
}

impl Screen {
    pub fn new(size: Size, face: Face) -> Self {
        let ears = Ears::default();
        let config = Config { scrolling_history: SCROLLBACK, ..Config::default() };
        let term = Term::new(config, &size, ears.clone());
        let mut screen = Self { term, ears, parser: Processor::new(), size, face, rows: Vec::new(), link: None };
        screen.redraw(None);
        screen
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn face(&self) -> Face {
        self.face
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// Starts over, for a connection that starts over.
    pub fn reset(&mut self) {
        *self = Self::new(self.size, self.face);
    }

    pub fn resize(&mut self, size: Size) {
        if size != self.size {
            self.size = size;
            self.link = None;
            self.term.resize(size);
        }
    }

    /// Reads what the program wrote.
    pub fn feed(&mut self, bytes: &[u8]) -> Came {
        self.parser.advance(&mut self.term, bytes);
        self.link = None;
        let mut came = Came::default();
        for event in self.ears.0.take() {
            match event {
                Event::PtyWrite(text) => came.back.extend(text.bytes()),
                Event::ColorRequest(index, say) => {
                    let is = self.term.colors()[index].unwrap_or_else(|| plain(index));
                    came.back.extend(say(is).bytes());
                }
                Event::TextAreaSizeRequest(say) => {
                    let (w, h) = self.face.cell;
                    let size = WindowSize { num_lines: self.size.rows, num_cols: self.size.cols, cell_width: w.round() as u16, cell_height: h.round() as u16 };
                    came.back.extend(say(size).bytes());
                }
                Event::ClipboardStore(_, text) => came.copied = Some(text),
                _ => {}
            }
        }
        came
    }

    /// Moves over what has scrolled away: up by `lines`, down by fewer than none.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    /// Back to where the program writes.
    pub fn show_end(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// The cell of a place on the screen, in points from its corner, and which half of the cell it is in.
    pub fn at(&self, x: f32, y: f32) -> (Point, Side) {
        let (w, h) = self.face.cell;
        let across = (x / w).clamp(0.0, f32::from(self.size.cols) - 0.01);
        let down = (y / h).clamp(0.0, f32::from(self.size.rows) - 0.01);
        let line = Line(down as i32 - self.term.grid().display_offset() as i32);
        (Point::new(line, Column(across as usize)), if across.fract() < 0.5 { Side::Left } else { Side::Right })
    }

    /// Selects from there on: by letters, by words with two clicks, by lines with three.
    pub fn select(&mut self, (point, side): (Point, Side), clicks: u32) {
        let by = match clicks {
            0 | 1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        self.term.selection = Some(Selection::new(by, point, side));
    }

    pub fn select_to(&mut self, (point, side): (Point, Side)) {
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, side);
        }
    }

    pub fn unselect(&mut self) {
        self.term.selection = None;
    }

    pub fn selected(&self) -> Option<String> {
        self.term.selection_to_string().filter(|text| !text.is_empty())
    }

    /// The address at `point`, and the cells it is written in: a link the program made, or one that is spelled out.
    fn link_at(&self, point: Point) -> Option<(String, (Point, Point))> {
        let grid = self.term.grid();
        if let Some(made) = grid[point].hyperlink() {
            let same = |col: &usize| grid[Point::new(point.line, Column(*col))].hyperlink().as_ref() == Some(&made);
            let from = (0..point.column.0).rev().take_while(same).last().unwrap_or(point.column.0);
            let to = (point.column.0..self.size.columns()).take_while(same).last()?;
            return Some((made.uri().to_owned(), (Point::new(point.line, Column(from)), Point::new(point.line, Column(to)))));
        }
        let (from, to) = (self.term.line_search_left(point), self.term.line_search_right(point));
        let cells: Vec<(Point, char)> = grid
            .iter_from(Point::new(from.line, Column(0)))
            .take_while(|cell| cell.point <= to)
            .filter(|cell| !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER))
            .map(|cell| (cell.point, cell.c))
            .collect();
        // `iter_from` starts after the point it is given.
        let first = Point::new(from.line, Column(0));
        let cells: Vec<(Point, char)> = std::iter::once((first, grid[first].c)).chain(cells).collect();
        let here = cells.iter().position(|(at, _)| *at == point)?;
        let letters: Vec<char> = cells.iter().map(|(_, c)| *c).collect();
        let (start, end) = address(&letters, here)?;
        Some((letters[start..end].iter().collect(), (cells[start].0, cells[end - 1].0)))
    }

    /// The address that is under a place on the screen.
    pub fn link(&self, x: f32, y: f32) -> Option<String> {
        self.link_at(self.at(x, y).0).map(|(url, _)| url)
    }

    /// Marks the link under the pointer. True when that is another than before.
    pub fn point_at(&mut self, at: Option<(f32, f32)>) -> bool {
        let link = at.and_then(|(x, y)| self.link_at(self.at(x, y).0)).map(|(_, cells)| cells);
        std::mem::replace(&mut self.link, link) != link
    }

    pub fn on_link(&self) -> bool {
        self.link.is_some()
    }

    pub fn rows(&self) -> Vec<Rc<GridRow>> {
        self.rows.iter().map(|(_, row)| row.clone()).collect()
    }

    /// The cursor's column and row while it can be seen.
    pub fn cursor(&self) -> Option<(u16, u16)> {
        let content = self.term.renderable_content();
        let row = content.cursor.point.line.0 + content.display_offset as i32;
        let shows = content.cursor.shape != CursorShape::Hidden && (0..i32::from(self.size.rows)).contains(&row);
        shows.then_some((content.cursor.point.column.0 as u16, row as u16))
    }

    /// Makes the rows that aren't what they were. `cursor` says how to draw it: hollow without the keyboard, nothing in a
    /// blink. True when any row changed.
    pub fn redraw(&mut self, cursor: Option<bool>) -> bool {
        let content = self.term.renderable_content();
        let (offset, colors, selection) = (content.display_offset as i32, content.colors, content.selection);
        let shape = match (content.cursor.shape, cursor) {
            (CursorShape::Hidden, _) | (_, None) => CursorShape::Hidden,
            (_, Some(false)) => CursorShape::HollowBlock,
            (shape, Some(true)) => shape,
        };
        let mark = Mark { at: content.cursor.point, shape, selection, link: self.link };
        let grid = self.term.grid();
        let mut changed = self.rows.len() != self.size.screen_lines();
        let mut rows = Vec::with_capacity(self.size.screen_lines());
        for row in 0..i32::from(self.size.rows) {
            let line = Line(row - offset);
            let cells = (0..self.size.columns()).map(|col| &grid[Point::new(line, Column(col))]);
            let drawn = draw(cells, line, &mark, colors);
            match self.rows.get(row as usize) {
                Some((had, shaped)) if *had == drawn => rows.push((drawn, shaped.clone())),
                _ => {
                    changed = true;
                    let shaped = Rc::new(shape_row(&drawn, self.face));
                    rows.push((drawn, shaped));
                }
            }
        }
        self.rows = rows;
        changed
    }

    /// The text that shows, a line for each row.
    #[cfg(test)]
    pub fn text(&self) -> String {
        self.rows.iter().map(|(_, row)| row.reading().0 + "\n").collect()
    }
}

/// What is marked on the screen besides the text.
struct Mark {
    at: Point,
    shape: CursorShape,
    selection: Option<SelectionRange>,
    link: Option<(Point, Point)>,
}

fn draw<'a>(cells: impl Iterator<Item = &'a Cell>, line: Line, mark: &Mark, colors: &Colors) -> Drawn {
    let ground = color(Ink::Named(NamedColor::Background), colors, false);
    let mut d = Drawn::default();
    for (n, cell) in cells.enumerate() {
        let (col, point, flags) = (n as u16, Point::new(line, Column(n)), cell.flags);
        d.wraps |= flags.contains(Flags::WRAPLINE);
        let bold = flags.contains(Flags::BOLD);
        let (mut ink, mut back) = (color(cell.fg, colors, bold), color(cell.bg, colors, false));
        if flags.contains(Flags::INVERSE) {
            (ink, back) = (back, ink);
        }
        if mark.selection.as_ref().is_some_and(|s| s.contains(point)) {
            back = crate::theme::tint(back, Color::srgb(SELECTED), 0.4);
        }
        // A wide letter's second half goes with its first, cursor and all.
        let on = mark.at == point || flags.contains(Flags::WIDE_CHAR_SPACER) && mark.at.line == line && mark.at.column.0 + 1 == n;
        if on && mark.shape == CursorShape::Block {
            (ink, back) = (Color::srgb(BACK), color(Ink::Named(NamedColor::Cursor), colors, false));
        }
        if back != ground {
            run(&mut d.fills, col, 1, back);
        }
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            d.text.push(' ');
            continue;
        }
        let dim = flags.contains(Flags::DIM);
        if dim {
            ink = crate::theme::tint(ink, back, 0.5);
        }
        if !is_drawing(cell.c) {
            ink = readable(ink, back, if dim { CONTRAST / 2.0 } else { CONTRAST });
        }
        let width = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
        if mark.at == point && !matches!(mark.shape, CursorShape::Hidden | CursorShape::Block) {
            d.cursor = Some((col, width, mark.shape));
        }
        let look = Look { ink, bold, italic: flags.contains(Flags::ITALIC) };
        let hidden = flags.contains(Flags::HIDDEN);
        if (' '..='~').contains(&cell.c) && cell.zerowidth().is_none() || hidden {
            d.text.push(if hidden { ' ' } else { cell.c });
            if cell.c != ' ' && !hidden {
                run(&mut d.looks, col, 1, look);
            }
        } else if cell.c == '\t' {
            d.text.push(' ');
        } else {
            d.text.push(' ');
            let letter: String = std::iter::once(cell.c).chain(cell.zerowidth().into_iter().flatten().copied()).collect();
            d.pins.push((col, width, letter, look));
        }
        let linked = mark.link.is_some_and(|(from, to)| (from..=to).contains(&point));
        let under = match flags {
            f if f.contains(Flags::DOUBLE_UNDERLINE) => Some(Rule::Double),
            f if f.contains(Flags::UNDERCURL) => Some(Rule::Curl),
            f if f.contains(Flags::DOTTED_UNDERLINE) => Some(Rule::Dots),
            f if f.contains(Flags::DASHED_UNDERLINE) => Some(Rule::Dashes),
            f if f.contains(Flags::UNDERLINE) || linked => Some(Rule::Under),
            _ => None,
        };
        if let Some(under) = under {
            let ink = cell.underline_color().map_or(ink, |c| color(c, colors, false));
            run_rule(&mut d.rules, col, width, under, ink);
        }
        if flags.contains(Flags::STRIKEOUT) {
            run_rule(&mut d.rules, col, width, Rule::Strike, ink);
        }
    }
    d
}

fn run_rule(rules: &mut Vec<(u16, u16, Rule, Color)>, col: u16, width: u16, rule: Rule, ink: Color) {
    match rules.iter_mut().rev().find(|(_, _, of, _)| *of == rule) {
        Some((_, end, _, had)) if *end == col && *had == ink => *end = col + width,
        _ => rules.push((col, col + width, rule, ink)),
    }
}

fn shape_row(d: &Drawn, face: Face) -> GridRow {
    let front = Color::srgb(FRONT);
    let spans = d.looks.iter().filter(|(_, _, l)| *l != Look { ink: front, bold: false, italic: false });
    let spans = spans.map(|(from, to, look)| {
        let span = Span::new(usize::from(*from), usize::from(*to)).color(look.ink);
        let span = if look.bold { span.weight(650.0) } else { span };
        if look.italic { span.italic() } else { span }
    });
    let mut row = GridRow::new(d.text.clone(), spans.collect(), face.style(false)).color(front).wraps(d.wraps);
    for (col, width, letter, look) in &d.pins {
        row = if look.italic {
            row.cell_rich(*col, *width, letter.clone(), vec![Span::new(0, letter.len()).italic()], face.style(look.bold), look.ink)
        } else {
            row.cell(*col, *width, letter.clone(), face.style(look.bold), look.ink)
        };
    }
    for (from, to, fill) in &d.fills {
        row = row.fill(*from, *to, *fill);
    }
    let rules = d.rules.iter().map(|(from, to, rule, ink)| {
        let over = usize::from(*from)..usize::from(*to);
        let line = if *rule == Rule::Strike { TextDecoration::strikethrough(over) } else { TextDecoration::underline(over) }.color(*ink);
        match rule {
            Rule::Under | Rule::Strike => line,
            Rule::Double => line.double(),
            Rule::Curl => line.wavy(),
            Rule::Dots => line.dotted(),
            Rule::Dashes => line.dashed(),
        }
    });
    row = row.text_decorations(rules);
    let Some((col, width, shape)) = d.cursor else { return row };
    let ((w, h), ink) = (face.cell, Color::srgb(CURSOR));
    let (x, wide) = (f32::from(col) * w, f32::from(width) * w);
    row.shape(match shape {
        CursorShape::Beam => Shape::new().rect([x, 0.0, 1.5, h], ink),
        CursorShape::Underline => Shape::new().rect([x, h - 2.0, wide, 2.0], ink),
        _ => {
            Shape::new().rect([x, 0.0, wide, 1.0], ink).rect([x, h - 1.0, wide, 1.0], ink).rect([x, 0.0, 1.0, h], ink).rect([x + wide - 1.0, 0.0, 1.0, h], ink)
        }
    })
}

/// The web address in `letters` that `here` is part of, as xterm's links addon finds them.
fn address(letters: &[char], here: usize) -> Option<(usize, usize)> {
    let ends = |c: char| c.is_whitespace() || c == '\0' || "\"'!*(){}|\\^<>`".contains(c);
    let start = (0..=here).rev().take_while(|n| !ends(letters[*n])).last()?;
    let whole = &letters[start..];
    let starts = |at: usize| ["https://", "http://"].iter().find(|s| whole[at..].iter().copied().take(s.len()).eq(s.chars())).map(|s| at + s.len());
    let (at, body) = (0..=here - start).rev().find_map(|at| starts(at).map(|body| (at, body)))?;
    let end = whole.iter().position(|c| ends(*c)).unwrap_or(whole.len());
    // What closes a sentence isn't part of its last word.
    let end = (body..end).rev().find(|n| !"\"':,.!?{}|\\^~[]`()<>".contains(whole[*n]))? + 1;
    (at + start..end + start).contains(&here).then_some((at + start, end + start))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FACE: Face = Face { size: 13.0, cell: (8.0, 16.0) };

    fn screen(said: &str) -> Screen {
        let mut s = Screen::new(Size { cols: 20, rows: 4 }, FACE);
        s.feed(said.as_bytes());
        s.redraw(Some(true));
        s
    }

    #[test]
    fn a_row_is_kept_until_it_changes() {
        let mut s = screen("one\r\ntwo \x1b[1;31mred\x1b[0m\r\n漢 é│");
        assert_eq!(s.text(), "one\ntwo red\n漢 é│\n\n");
        let before = s.rows();
        s.feed(b"!");
        assert!(s.redraw(Some(true)));
        let after = s.rows();
        assert!(Rc::ptr_eq(&before[0], &after[0]) && Rc::ptr_eq(&before[1], &after[1]) && !Rc::ptr_eq(&before[2], &after[2]));
        assert!(!s.redraw(Some(true)));
        // Bold red is the bright one.
        assert_eq!(s.rows[1].0.looks[1], (4, 7, Look { ink: Color::srgb(0xfc_a5a5), bold: true, italic: false }));
        assert_eq!(s.rows[2].0.pins.iter().map(|p| (p.0, p.1, p.2.as_str())).collect::<Vec<_>>(), [(0, 2, "漢"), (3, 1, "é"), (4, 1, "│")]);
    }

    #[test]
    fn letters_can_be_read_on_what_is_behind_them() {
        let s = screen("\x1b[38;5;16mdark\x1b[0m \x1b[7mturned\x1b[0m");
        let Look { ink, .. } = s.rows[0].0.looks[0].2;
        assert!(contrast(ink, Color::srgb(BACK)) >= CONTRAST);
        assert_eq!(s.rows[0].0.fills[0], (5, 11, Color::srgb(FRONT)));
        assert_eq!(s.rows[0].0.looks[1].2.ink, Color::srgb(BACK));
        assert_eq!((plain(196), plain(244)), (Rgb { r: 255, g: 0, b: 0 }, Rgb { r: 128, g: 128, b: 128 }));
    }

    #[test]
    fn what_a_program_asks_is_answered() {
        let mut s = screen("");
        assert_eq!(s.feed(b"ab\x1b[6n").back, b"\x1b[1;3R");
        assert_eq!(s.feed(b"\x1b]11;?\x07").back, b"\x1b]11;rgb:0b0b/0b0b/0e0e\x07");
        assert_eq!(s.feed(b"\x1b]52;c;a2lhIG9yYQ==\x07").copied.as_deref(), Some("kia ora"));
        assert!(s.feed(b"\x1b]52;c;?\x07").back.is_empty(), "a program never reads the clipboard");
    }

    #[test]
    fn words_and_lines_are_selected() {
        let mut s = screen("kia ora koutou katoa, e te iwi");
        s.select(s.at(4.5 * 8.0, 2.0), 2);
        assert_eq!(s.selected().as_deref(), Some("ora"));
        s.select(s.at(1.0, 2.0), 3);
        assert_eq!(s.selected().as_deref(), Some("kia ora koutou katoa, e te iwi\n"));
        s.select(s.at(0.0, 2.0), 1);
        s.select_to(s.at(2.9 * 8.0, 2.0));
        assert_eq!(s.selected().as_deref(), Some("kia"));
        s.redraw(Some(true));
        assert_eq!(s.rows[0].0.fills.first().map(|f| (f.0, f.1)), Some((0, 3)));
        s.unselect();
        assert_eq!(s.selected(), None);
    }

    #[test]
    fn the_cursor_is_hollow_without_the_keyboard() {
        let mut s = screen("ab");
        assert_eq!(s.cursor(), Some((2, 0)));
        assert_eq!(s.rows[0].0.fills, [(2, 3, Color::srgb(CURSOR))]);
        s.redraw(Some(false));
        assert_eq!((s.rows[0].0.fills.len(), s.rows[0].0.cursor), (0, Some((2, 1, CursorShape::HollowBlock))));
        s.redraw(None);
        assert_eq!(s.rows[0].0.cursor, None);
        s.feed(b"\x1b[?25l");
        assert_eq!(s.cursor(), None);
    }

    #[test]
    fn an_address_is_found_over_the_edge_of_a_row() {
        let mut s = screen("see (https://kiwi.example/a/b?c=1), ok");
        let url = Some("https://kiwi.example/a/b?c=1".to_owned());
        assert_eq!((s.link(6.0 * 8.0, 1.0), s.link(2.0 * 8.0, 17.0)), (url.clone(), url));
        assert_eq!((s.link(0.0, 1.0), s.link(4.0 * 8.0, 1.0)), (None, None));
        assert!(s.point_at(Some((6.0 * 8.0, 1.0))) && s.on_link() && s.redraw(Some(true)));
        assert!(!s.point_at(Some((7.0 * 8.0, 1.0))) && s.point_at(None));
        let made = screen("\x1b]8;;https://a.example/x\x1b\\docs\x1b]8;;\x1b\\ rest");
        assert_eq!((made.link(8.0, 1.0).as_deref(), made.link(6.0 * 8.0, 1.0)), (Some("https://a.example/x"), None));
    }

    #[test]
    fn a_smaller_screen_wraps_what_it_shows() {
        let mut s = screen("kia ora koutou");
        s.resize(Size { cols: 8, rows: 3 });
        s.redraw(Some(true));
        assert_eq!(s.text(), "koutou\n\n\n", "the first of it is scrolled away");
        s.scroll(1);
        s.redraw(Some(true));
        assert_eq!(s.text(), "kia ora\nkoutou\n\n");
    }
}
