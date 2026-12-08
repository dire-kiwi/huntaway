//! Selecting the page's text with the mouse, as a browser's page has it: one selection in the page at a time, from where
//! the mouse was pressed to where it is, by the character (a double press: by the word; a triple: by the line), kept as
//! the text scrolls out of view, dropped by a press elsewhere, and copied as plain text with Ctrl/Cmd+C ([`on_copy`]).
//!
//! What can be selected is an area: a text of blocks (a message's lines, a file's), each a line of text drawn by an
//! element that tells where it is ([`Shape`]). A Markdown document is one ([`crate::Markdown`] drives the functions here
//! itself); any other text is an [`Area`]: [`Area::wrap`] round its element, its lines drawn with [`Area::line`]
//! (GPUI's own text) or placed by an element that lays its own out ([`Area::place`]). [`text`] is one of a text in the
//! style round it.
//!
//! ```ignore
//! let area = Area::new("tool:1-out", Text::new(output));
//! area.wrap(div().children(lines.map(|(i, l)| area.line(i, StyledText::new(l)))))
//! ```
//!
//! Fingers don't select: a drag scrolls and a tap presses, as GPUI's gestures have them, and a long press is the
//! browser's.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, CursorStyle, DispatchPhase, Element, ElementId,
    GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point,
    ScrollDelta, ScrollEvent, SharedString, StyledText, TextLayout, Window, fill, point, px, size,
};

mod area;
mod plain;

pub use area::{Area, Line, Mouse, OnClick, Selectable, Shape, follow_mouse, pos_at, untabbed};
pub use plain::{Plain, text};

/// A place in an area's text: a block (its index, in reading order) and a byte in its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub block: usize,
    pub offset: usize,
}

/// An area's text, all of it, drawn or not: what a selection copies.
pub trait Lines {
    fn count(&self) -> usize;
    fn text(&self, block: usize) -> Cow<'_, str>;
    /// What goes between the block and the one before it, when both are copied.
    fn sep(&self, _block: usize) -> &'static str {
        "\n"
    }
}

/// A text as it is, a block a line.
pub struct Text {
    text: SharedString,
    lines: Vec<Range<usize>>,
}

impl Text {
    pub fn new(text: impl Into<SharedString>) -> Rc<Text> {
        let text: SharedString = text.into();
        let mut at = 0;
        let lines = text
            .split('\n')
            .map(|l| {
                let line = at..at + l.len();
                at = line.end + 1;
                line
            })
            .collect();
        Rc::new(Text { text, lines })
    }
}

impl Lines for Text {
    fn count(&self) -> usize {
        self.lines.len()
    }
    fn text(&self, block: usize) -> Cow<'_, str> {
        let line = self.lines.get(block).cloned().unwrap_or(0..0);
        Cow::Borrowed(&self.text[line])
    }
}

/// Blocks' texts, each with what goes before it ([`Lines::sep`]).
pub struct Blocks(pub Vec<(SharedString, &'static str)>);

impl Lines for Blocks {
    fn count(&self) -> usize {
        self.0.len()
    }
    fn text(&self, block: usize) -> Cow<'_, str> {
        Cow::Borrowed(self.0.get(block).map_or("", |(t, _)| t.as_ref()))
    }
    fn sep(&self, block: usize) -> &'static str {
        self.0.get(block).map_or("\n", |(_, sep)| sep)
    }
}

impl Lines for Vec<SharedString> {
    fn count(&self) -> usize {
        self.len()
    }
    fn text(&self, block: usize) -> Cow<'_, str> {
        Cow::Borrowed(self.get(block).map_or("", |t| t.as_ref()))
    }
}

/// What a selection grows by: the press that started it was single, double or triple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Char,
    Word,
    Block,
}

/// The page's selection.
struct Current {
    area: SharedString,
    lines: Rc<dyn Lines>,
    /// Where it was started: the place pressed, or the word or line there.
    anchor: (Pos, Pos),
    head: Pos,
    unit: Unit,
    /// The button is still down.
    dragging: bool,
    /// The press took a selection there was on (Shift).
    extended: bool,
    /// Where the button went down, and where the mouse is as it's dragged.
    down: Point<Pixels>,
    at: Point<Pixels>,
}

impl Current {
    /// From and to, in reading order.
    fn range(&self) -> (Pos, Pos) {
        let (from, to) = around(&*self.lines, self.head, self.unit);
        (self.anchor.0.min(from), self.anchor.1.max(to))
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) };
    static COPIER: RefCell<Option<Copier>> = const { RefCell::new(None) };
    /// Whether the page is being scrolled by a drag past an area's edge.
    static SCROLLING: Cell<bool> = const { Cell::new(false) };
}

type Copier = Rc<dyn Fn(&str, &mut App)>;

/// How text is put on the clipboard (the page's own way); else GPUI's.
pub fn set_copier(f: impl Fn(&str, &mut App) + 'static) {
    COPIER.with(|c| *c.borrow_mut() = Some(Rc::new(f)));
}

/// The word round `at` (letters, digits and `_`), or the run of other characters there.
pub fn word_at(text: &str, at: usize) -> Range<usize> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let at = floor(text, at);
    let kind = |c: char| (is_word(c), c.is_whitespace());
    let Some(here) = text[at..]
        .chars()
        .next()
        .or_else(|| text[..at].chars().next_back())
        .map(kind)
    else {
        return at..at;
    };
    let same = |c: char| kind(c) == here;
    let start = text[..at]
        .char_indices()
        .rev()
        .take_while(|(_, c)| same(*c))
        .last()
        .map_or(at, |(i, _)| i);
    let end = text[at..]
        .char_indices()
        .take_while(|(_, c)| same(*c))
        .last()
        .map_or(at, |(i, c)| at + i + c.len_utf8());
    start..end
}

/// `at`, or the character's start before it.
fn floor(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// What's selected by the unit at `pos`.
fn around(lines: &dyn Lines, pos: Pos, unit: Unit) -> (Pos, Pos) {
    let at = |offset| Pos {
        block: pos.block,
        offset,
    };
    match unit {
        Unit::Char => (pos, pos),
        Unit::Word => {
            let r = word_at(&lines.text(pos.block), pos.offset);
            (at(r.start), at(r.end))
        }
        Unit::Block => (at(0), at(lines.text(pos.block).len())),
    }
}

/// Starts a selection in `area` where the mouse was pressed (or, with Shift, takes the one there to it).
pub fn press(
    area: &SharedString,
    lines: Rc<dyn Lines>,
    pos: Pos,
    e: &MouseDownEvent,
    window: &mut Window,
) {
    let unit = match e.click_count {
        0 | 1 => Unit::Char,
        2 => Unit::Word,
        _ => Unit::Block,
    };
    CURRENT.with(|c| {
        let mut c = c.borrow_mut();
        match c.as_mut().filter(|c| c.area == *area) {
            Some(c) if e.modifiers.shift => {
                c.lines = lines;
                c.head = pos;
                c.unit = Unit::Char;
                c.dragging = true;
                c.extended = true;
                c.down = e.position;
                c.at = e.position;
            }
            _ => {
                *c = Some(Current {
                    area: area.clone(),
                    anchor: around(&*lines, pos, unit),
                    head: pos,
                    unit,
                    lines,
                    dragging: true,
                    extended: false,
                    down: e.position,
                    at: e.position,
                })
            }
        }
    });
    window.refresh();
}

/// The mouse moved with its button down: the selection of `area`, if it's being made, goes to `pos`.
fn drag(area: &SharedString, at: Point<Pixels>, pos: Option<Pos>, window: &mut Window) {
    let moved = CURRENT.with(|c| {
        let mut c = c.borrow_mut();
        let Some(c) = c.as_mut().filter(|c| c.dragging && c.area == *area) else {
            return false;
        };
        c.at = at;
        match pos {
            Some(p) if p != c.head => {
                c.head = p;
                true
            }
            _ => false,
        }
    });
    if moved {
        window.refresh();
    }
}

/// How far the mouse may move with its button down and still click what it's on.
const CLICK: Pixels = px(3.);

/// What letting the button go did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Released {
    /// Nothing of this area, or a selection dragged.
    Drag,
    /// A click that selects nothing.
    Click,
    /// A click that selected too: the second of a double-click, or one with Shift.
    Selecting,
}

/// The button was let go at `at`.
fn release(area: &SharedString, at: Point<Pixels>) -> Released {
    CURRENT.with(|current| {
        let mut current = current.borrow_mut();
        let Some(c) = current.as_mut().filter(|c| c.dragging && c.area == *area) else {
            return Released::Drag;
        };
        c.dragging = false;
        let (from, to) = c.range();
        let still = (c.down.x - at.x).abs() < CLICK && (c.down.y - at.y).abs() < CLICK;
        if from == to || (still && c.unit == Unit::Char && !c.extended) {
            *current = None;
            Released::Click
        } else if still {
            Released::Selecting
        } else {
            Released::Drag
        }
    })
}

/// Whether a press has started a selection (one in an area inside another is the inner one's).
fn pressing() -> bool {
    CURRENT.with(|c| c.borrow().as_ref().is_some_and(|c| c.dragging))
}

/// Whether the mouse is selecting in `area`.
pub fn dragging(area: &str) -> bool {
    CURRENT.with(|c| {
        c.borrow()
            .as_ref()
            .is_some_and(|c| c.dragging && c.area == area)
    })
}

/// Selects from `anchor` to `head` in `area`.
pub fn select(area: &SharedString, lines: Rc<dyn Lines>, anchor: Pos, head: Pos) {
    CURRENT.with(|c| {
        *c.borrow_mut() = Some(Current {
            area: area.clone(),
            lines,
            anchor: (anchor, anchor),
            head,
            unit: Unit::Char,
            dragging: false,
            extended: false,
            down: Point::default(),
            at: Point::default(),
        })
    });
}

/// Selects all of `area`.
pub fn select_all(area: &SharedString, lines: Rc<dyn Lines>) {
    let Some(last) = lines.count().checked_sub(1) else {
        return;
    };
    let end = Pos {
        block: last,
        offset: lines.text(last).len(),
    };
    let start = Pos {
        block: 0,
        offset: 0,
    };
    select(area, lines, start, end);
}

/// Drops the page's selection if it's `area`'s.
pub fn clear(area: &str) {
    CURRENT.with(|c| {
        let mut c = c.borrow_mut();
        if c.as_ref().is_some_and(|c| c.area == area) {
            *c = None;
        }
    });
}

/// Drops the page's selection. Whether there was one.
fn clear_any() -> bool {
    CURRENT.with(|c| c.borrow_mut().take()).is_some()
}

/// A press anywhere on the page, before what's under it has it, drops what's selected: the page's root's handler (an
/// area's own is only there while it's drawn).
pub fn on_press(e: &MouseDownEvent, window: &mut Window, _: &mut App) {
    if e.button == MouseButton::Left && !e.modifiers.shift && clear_any() {
        window.refresh();
    }
}

/// `area`'s text is now `lines`: what's selected of it stays so if it's still there (a message that grew).
pub fn set_lines(area: &str, lines: Rc<dyn Lines>) {
    CURRENT.with(|current| {
        let mut current = current.borrow_mut();
        let Some(c) = current.as_mut().filter(|c| c.area == area) else {
            return;
        };
        if Rc::ptr_eq(&c.lines, &lines) {
            return;
        }
        let (_, end) = c.range();
        let kept = (0..=end.block).all(|i| {
            let (old, new) = (c.lines.text(i), lines.text(i));
            if i == end.block {
                let upto = floor(&old, end.offset);
                i < lines.count() && new.get(..upto) == Some(&old[..upto])
            } else {
                i < lines.count() && new == old
            }
        });
        if kept {
            c.lines = lines;
        } else {
            *current = None;
        }
    });
}

/// What of `area` is selected, from and to in reading order (the same place when nothing is).
pub fn range_in(area: &str) -> Option<(Pos, Pos)> {
    CURRENT.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|c| c.area == area)
            .map(Current::range)
    })
}

/// Which bytes of block `block` are selected in `range`. A block selected past its end shows its line break selected.
pub fn of_block(range: (Pos, Pos), block: usize, len: usize) -> Option<Range<usize>> {
    let (s, e) = range;
    if s == e || block < s.block || block > e.block {
        return None;
    }
    let start = if block == s.block { s.offset } else { 0 };
    let end = if block == e.block { e.offset } else { len + 1 };
    Some(start..end)
}

/// The text of `lines` from `s` to `e`, as copying gives it.
fn text_between(lines: &dyn Lines, s: Pos, e: Pos) -> String {
    let mut out = String::new();
    let last = e.block.min(lines.count().saturating_sub(1));
    for i in s.block..=last {
        let t = lines.text(i);
        let from = if i == s.block { floor(&t, s.offset) } else { 0 };
        let to = if i == e.block {
            floor(&t, e.offset)
        } else {
            t.len()
        };
        if i > s.block {
            out.push_str(lines.sep(i));
        }
        out.push_str(t.get(from..to).unwrap_or(""));
    }
    out
}

/// What's selected in `area`, as copying gives it.
pub fn text_in(area: &str) -> Option<String> {
    CURRENT.with(|c| {
        let c = c.borrow();
        let c = c.as_ref().filter(|c| c.area == area)?;
        let (s, e) = c.range();
        (s != e).then(|| text_between(&*c.lines, s, e))
    })
}

/// What's selected in the page, as copying gives it.
pub fn selected_text() -> Option<String> {
    let area = CURRENT.with(|c| c.borrow().as_ref().map(|c| c.area.clone()))?;
    text_in(&area)
}

/// Copies what's selected in the page. False when nothing is.
pub fn copy_selected(cx: &mut App) -> bool {
    let Some(text) = selected_text() else {
        return false;
    };
    match COPIER.with(|c| c.borrow().clone()) {
        Some(copy) => copy(&text, cx),
        None => cx.write_to_clipboard(ClipboardItem::new_string(text)),
    }
    true
}

/// Ctrl/Cmd+C on the page, with no field or Markdown under the keys to take it: the page's root's handler.
pub fn on_copy(_: &crate::Copy, _: &mut Window, cx: &mut App) {
    if !copy_selected(cx) {
        cx.propagate();
    }
}

/// Ctrl/Cmd+A on the page, with no field under the keys: the rest of the text the selection is in (a browser's takes
/// the whole page's).
pub fn on_select_all(_: &crate::SelectAll, window: &mut Window, cx: &mut App) {
    let at = CURRENT.with(|c| {
        c.borrow()
            .as_ref()
            .map(|c| (c.area.clone(), c.lines.clone()))
    });
    match at {
        Some((area, lines)) => {
            select_all(&area, lines);
            window.refresh();
        }
        None => cx.propagate(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(block: usize, offset: usize) -> Pos {
        Pos { block, offset }
    }

    #[test]
    fn a_word_is_what_a_double_press_takes() {
        let t = "let naïve_x = a+b;";
        assert_eq!(&t[word_at(t, 6)], "naïve_x");
        assert_eq!(&t[word_at(t, 4)], "naïve_x");
        assert_eq!(&t[word_at(t, 3)], " ");
        assert_eq!(&t[word_at(t, t.len())], ";");
        assert_eq!(word_at("", 0), 0..0);
    }

    #[test]
    fn copies_from_one_line_into_another() {
        let lines = Text::new("one\n\n  three");
        assert_eq!(text_between(&*lines, pos(0, 1), pos(2, 4)), "ne\n\n  th");
        assert_eq!(text_between(&*lines, pos(2, 2), pos(2, 99)), "three");
    }

    #[test]
    fn by_words_and_lines_the_selection_keeps_what_it_started_with() {
        let lines: Rc<dyn Lines> = Text::new("alpha beta\ngamma delta");
        let mut c = Current {
            area: "a".into(),
            anchor: around(&*lines, pos(0, 7), Unit::Word),
            head: pos(1, 8),
            unit: Unit::Word,
            lines,
            dragging: true,
            extended: false,
            down: Point::default(),
            at: Point::default(),
        };
        assert_eq!(c.range(), (pos(0, 6), pos(1, 11)));
        // Back over the start: the word it started with stays.
        c.head = pos(0, 1);
        assert_eq!(c.range(), (pos(0, 0), pos(0, 10)));
        c.unit = Unit::Block;
        c.head = pos(1, 2);
        assert_eq!(c.range(), (pos(0, 6), pos(1, 11)));
    }
}
