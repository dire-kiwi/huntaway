//! The emulator: vte's parser driving a grid of cells, as xterm.js keeps its buffer. The normal screen keeps up to
//! [`SCROLLBACK`] lines above it (xterm.js's `scrollback: 1000`; tmux keeps the real history), the alternate screen
//! none. What the terminal answers the program (device attributes, the cursor's position, colour queries) is kept for
//! the caller to send ([`Term::take_replies`]), and what the program copies with OSC 52 ([`Term::take_clipboard`]).

use std::collections::VecDeque;
use std::time::Duration;

use base64::Engine;
use unicode_width::UnicodeWidthChar;
use vte::ansi::{
    Attr, CharsetIndex, ClearMode, Color, CursorShape, CursorStyle, Handler, LineClearMode, Mode,
    NamedMode, NamedPrivateMode, PrivateMode, Processor, Rgb, StandardCharset, TabulationClearMode,
    Timeout,
};

use crate::colors::Palette;

/// Lines kept above the normal screen.
pub const SCROLLBACK: usize = 1000;
/// How long a synchronized update (DECSET 2026) may hold the screen back.
const SYNC_TIMEOUT: Duration = Duration::from_millis(150);

/// A cell's attributes.
pub mod flags {
    pub const BOLD: u16 = 1;
    pub const DIM: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    pub const UNDERLINE: u16 = 1 << 3;
    pub const INVERSE: u16 = 1 << 4;
    pub const HIDDEN: u16 = 1 << 5;
    pub const STRIKE: u16 = 1 << 6;
    /// The second half of a wide character: drawn by the cell before it.
    pub const SPACER: u16 = 1 << 7;
    /// A character two cells wide.
    pub const WIDE: u16 = 1 << 8;
}

/// A cell's colour as the program gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Paint {
    #[default]
    Default,
    /// 0-255: the 16 theme colours and xterm's 256.
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// The pen a cell was written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pen {
    pub fg: Paint,
    pub bg: Paint,
    pub flags: u16,
}

impl Pen {
    pub fn has(&self, flag: u16) -> bool {
        self.flags & flag != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub c: char,
    /// Combining marks after `c`.
    pub extra: Option<Box<str>>,
    pub pen: Pen,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            c: ' ',
            extra: None,
            pen: Pen::default(),
        }
    }
}

impl Cell {
    /// An erased cell: blank, keeping the pen's background (xterm's background colour erase).
    fn erased(pen: &Pen) -> Self {
        Self {
            c: ' ',
            extra: None,
            pen: Pen {
                fg: Paint::Default,
                bg: pen.bg,
                flags: 0,
            },
        }
    }

    /// Its text: the character and its marks.
    pub fn text(&self) -> String {
        let mut s = String::from(self.c);
        if let Some(e) = &self.extra {
            s.push_str(e);
        }
        s
    }
}

/// A line of the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// It goes on in the next line (the program's text wrapped at the edge).
    pub wrapped: bool,
}

impl Row {
    fn blank(cols: usize, pen: &Pen) -> Self {
        Self {
            cells: vec![Cell::erased(pen); cols],
            wrapped: false,
        }
    }

    /// Its text from `from` to `to` (columns), without the spacers of wide characters; trailing blanks dropped when
    /// `trim`.
    pub fn text(&self, from: usize, to: usize, trim: bool) -> String {
        let mut s = String::new();
        for cell in self.cells.iter().take(to).skip(from) {
            if cell.pen.has(flags::SPACER) {
                continue;
            }
            s.push(cell.c);
            if let Some(e) = &cell.extra {
                s.push_str(e);
            }
        }
        if trim {
            s.truncate(s.trim_end_matches(' ').len());
        }
        s
    }
}

/// How the mouse is reported to the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseMode {
    #[default]
    Off,
    /// X10 (DECSET 9): presses only.
    Press,
    /// 1000: presses, releases and the wheel.
    Click,
    /// 1002: and moves while a button is down.
    Drag,
    /// 1003: and every move.
    Motion,
}

/// How a mouse report is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseEncoding {
    #[default]
    Default,
    Utf8,
    Sgr,
}

/// The terminal modes the view needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Modes {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
    pub show_cursor: bool,
    pub focus_events: bool,
    pub mouse: MouseMode,
    pub mouse_encoding: MouseEncoding,
    pub alt_screen: bool,
    pub reverse_video: bool,
    autowrap: bool,
    origin: bool,
    insert: bool,
    newline: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Self {
            app_cursor: false,
            app_keypad: false,
            bracketed_paste: false,
            show_cursor: true,
            focus_events: false,
            mouse: MouseMode::Off,
            mouse_encoding: MouseEncoding::Default,
            alt_screen: false,
            reverse_video: false,
            autowrap: true,
            origin: false,
            insert: false,
            newline: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Cursor {
    x: usize,
    y: usize,
    pen: Pen,
    /// At the right edge with the last character written: the next one wraps first.
    wrap_next: bool,
    charsets: [StandardCharset; 4],
    charset: CharsetIndex,
}

/// A screen: its lines (the normal one's history first), the cursor saved on it.
#[derive(Debug, Clone)]
struct Screen {
    lines: VecDeque<Row>,
    saved: Option<Cursor>,
}

/// A point in the whole buffer: a line counted from the first ever kept (so it stays put as history scrolls), a
/// column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Point {
    pub line: u64,
    pub col: usize,
}

/// What a selection takes: characters, whole words or whole lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectKind {
    Chars,
    Words,
    Lines,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Point,
    pub head: Point,
    pub kind: SelectKind,
}

/// The synchronized update's clock: vte buffers while it is set; [`Term::advance`] ends one that ran too long.
#[derive(Debug, Default)]
pub struct SyncClock(Option<web_time::Instant>);

impl Timeout for SyncClock {
    fn set_timeout(&mut self, duration: Duration) {
        self.0 = Some(web_time::Instant::now() + duration.min(SYNC_TIMEOUT));
    }
    fn clear_timeout(&mut self) {
        self.0 = None;
    }
    fn pending_timeout(&self) -> bool {
        self.0.is_some()
    }
}

/// The terminal: see the module.
pub struct Term {
    parser: Processor<SyncClock>,
    state: State,
}

/// What the parser drives (apart from the parser, so both can be borrowed).
pub struct State {
    cols: usize,
    rows: usize,
    normal: Screen,
    alt: Screen,
    cursor: Cursor,
    /// The scrolling region: its first line and the line after its last.
    top: usize,
    bottom: usize,
    tabs: Vec<bool>,
    pub modes: Modes,
    pub cursor_shape: CursorShape,
    pub cursor_blinking: bool,
    /// Lines of history above the screen shown (0: the screen itself).
    display_offset: usize,
    /// Lines dropped from the front of the normal screen's history, for [`Point`]s.
    dropped: u64,
    pub selection: Option<Selection>,
    pub palette: Palette,
    replies: Vec<u8>,
    clipboard: Option<String>,
    pub title: Option<String>,
    /// Something changed since [`Term::take_dirty`].
    dirty: bool,
}

impl Term {
    pub fn new(cols: usize, rows: usize) -> Self {
        let (cols, rows) = (cols.max(2), rows.max(1));
        let pen = Pen::default();
        let screen = || Screen {
            lines: (0..rows).map(|_| Row::blank(cols, &pen)).collect(),
            saved: None,
        };
        Self {
            parser: Processor::new(),
            state: State {
                cols,
                rows,
                normal: screen(),
                alt: screen(),
                cursor: Cursor::default(),
                top: 0,
                bottom: rows,
                tabs: tab_stops(cols),
                modes: Modes::default(),
                cursor_shape: CursorShape::Block,
                cursor_blinking: true,
                display_offset: 0,
                dropped: 0,
                selection: None,
                palette: Palette::default(),
                replies: vec![],
                clipboard: None,
                title: None,
                dirty: true,
            },
        }
    }

    /// Takes the program's output.
    pub fn advance(&mut self, bytes: &[u8]) {
        if self
            .parser
            .sync_timeout()
            .0
            .is_some_and(|at| web_time::Instant::now() >= at)
        {
            self.parser.stop_sync(&mut self.state);
        }
        self.parser.advance(&mut self.state, bytes);
        self.state.dirty = true;
    }

    /// Ends a synchronized update that's still holding the screen (its time is up, or the view is drawing anyway).
    pub fn flush_sync(&mut self) {
        if self.parser.sync_timeout().pending_timeout() {
            self.parser.stop_sync(&mut self.state);
        }
    }

    /// A reset, as `term.reset()` before a reconnection.
    pub fn reset(&mut self) {
        let (cols, rows, palette) = (self.state.cols, self.state.rows, self.state.palette.clone());
        *self = Term::new(cols, rows);
        self.state.palette = palette;
    }
}

impl std::ops::Deref for Term {
    type Target = State;
    fn deref(&self) -> &State {
        &self.state
    }
}

impl std::ops::DerefMut for Term {
    fn deref_mut(&mut self) -> &mut State {
        &mut self.state
    }
}

fn tab_stops(cols: usize) -> Vec<bool> {
    (0..cols).map(|c| c % 8 == 0 && c != 0).collect()
}

impl State {
    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// The cursor's column and line on the screen.
    pub fn cursor(&self) -> (usize, usize) {
        (self.cursor.x.min(self.cols - 1), self.cursor.y)
    }

    fn screen(&self) -> &Screen {
        if self.modes.alt_screen {
            &self.alt
        } else {
            &self.normal
        }
    }

    fn screen_mut(&mut self) -> &mut Screen {
        if self.modes.alt_screen {
            &mut self.alt
        } else {
            &mut self.normal
        }
    }

    /// Lines of history above the screen.
    pub fn history(&self) -> usize {
        self.screen().lines.len() - self.rows
    }

    pub fn display_offset(&self) -> usize {
        self.display_offset
    }

    /// Scrolls the view `lines` up into the history (negative: down), as far as there is.
    pub fn scroll_display(&mut self, lines: isize) {
        let to = (self.display_offset as isize + lines).clamp(0, self.history() as isize) as usize;
        if to != self.display_offset {
            self.display_offset = to;
            self.dirty = true;
        }
    }

    /// Back to the screen (typing scrolls to the bottom, as xterm.js's `scrollOnUserInput`).
    pub fn scroll_to_bottom(&mut self) {
        self.scroll_display(-(self.display_offset as isize));
    }

    /// The line shown at row `y` of the view (scrolled back by the display offset).
    pub fn view_row(&self, y: usize) -> &Row {
        let s = self.screen();
        let i = s.lines.len() - self.rows - self.display_offset + y;
        &s.lines[i]
    }

    /// The buffer point of a cell of the view.
    pub fn point_at(&self, col: usize, y: usize) -> Point {
        let i = self.screen().lines.len() - self.rows - self.display_offset + y;
        Point {
            line: self.base() + i as u64,
            col: col.min(self.cols - 1),
        }
    }

    /// The view's row of a buffer line, if it is on the screen shown.
    pub fn view_y(&self, line: u64) -> Option<usize> {
        let first =
            self.base() + (self.screen().lines.len() - self.rows - self.display_offset) as u64;
        (line >= first && line < first + self.rows as u64).then(|| (line - first) as usize)
    }

    fn base(&self) -> u64 {
        if self.modes.alt_screen {
            0
        } else {
            self.dropped
        }
    }

    fn line_at(&self, line: u64) -> Option<&Row> {
        let i = line.checked_sub(self.base())?;
        self.screen().lines.get(i as usize)
    }

    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// Whether anything changed since it was last asked.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::replace(&mut self.dirty, false)
    }

    // Resizing.

    /// Resizes the screen: rows lost at the bottom go (those under the cursor first), those at the top to the
    /// history; rows gained come back from the history first, as xterm.js does.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        if cols == self.cols && rows == self.rows {
            return;
        }
        let pen = Pen::default();
        let alt = self.modes.alt_screen;
        let mut other_y;
        for (is_alt, screen) in [(false, &mut self.normal), (true, &mut self.alt)] {
            let cursor_y = if is_alt == alt {
                &mut self.cursor.y
            } else {
                other_y = 0usize;
                &mut other_y
            };
            for row in screen.lines.iter_mut() {
                row.cells.resize(cols, Cell::default());
                // A wide character cut in half at the new edge.
                if let Some(last) = row.cells.last_mut()
                    && last.pen.has(flags::WIDE)
                {
                    *last = Cell::default();
                }
            }
            if rows < self.rows {
                let mut lose = self.rows - rows;
                // Blank lines under the cursor go first.
                let mut last_y = self.rows - 1;
                while lose > 0
                    && last_y > *cursor_y
                    && screen
                        .lines
                        .back()
                        .is_some_and(|r| r.cells.iter().all(|c| *c == Cell::default()))
                {
                    screen.lines.pop_back();
                    lose -= 1;
                    last_y -= 1;
                }
                // The rest scroll up into the history (gone on the alternate screen).
                *cursor_y = cursor_y.saturating_sub(lose);
                if is_alt {
                    for _ in 0..lose {
                        screen.lines.pop_front();
                    }
                }
            } else if rows > self.rows {
                let gain = rows - self.rows;
                let history = screen.lines.len() - self.rows;
                let back = if is_alt { 0 } else { gain.min(history) };
                *cursor_y += back;
                for _ in 0..gain - back {
                    screen.lines.push_back(Row::blank(cols, &pen));
                }
            }
            while screen.lines.len() < rows {
                screen.lines.push_back(Row::blank(cols, &pen));
            }
            if !is_alt {
                while screen.lines.len() > rows + SCROLLBACK {
                    screen.lines.pop_front();
                    self.dropped += 1;
                }
            }
        }
        self.cols = cols;
        self.rows = rows;
        // The cursors saved too: a program on the alternate screen gives back the shell's as it goes.
        let saved = [&mut self.normal.saved, &mut self.alt.saved];
        for c in saved.into_iter().flatten().chain([&mut self.cursor]) {
            c.y = c.y.min(rows - 1);
            c.x = c.x.min(cols - 1);
            c.wrap_next = false;
        }
        self.top = 0;
        self.bottom = rows;
        self.tabs = tab_stops(cols);
        self.display_offset = self.display_offset.min(self.history());
        self.selection = None;
        self.dirty = true;
    }

    // The selection.

    /// Starts a selection at `p`.
    pub fn select_start(&mut self, p: Point, kind: SelectKind) {
        self.selection = Some(Selection {
            anchor: p,
            head: p,
            kind,
        });
        self.dirty = true;
    }

    pub fn select_to(&mut self, p: Point) {
        if let Some(s) = &mut self.selection {
            s.head = p;
            self.dirty = true;
        }
    }

    pub fn clear_selection(&mut self) {
        if self.selection.take().is_some() {
            self.dirty = true;
        }
    }

    /// The selection's first and last cells (inclusive), widened to words or lines as its kind says; None for an
    /// empty one (a click without a drag).
    pub fn selection_range(&self) -> Option<(Point, Point)> {
        let s = self.selection?;
        let (mut a, mut b) = if s.anchor <= s.head {
            (s.anchor, s.head)
        } else {
            (s.head, s.anchor)
        };
        match s.kind {
            SelectKind::Chars => {
                if a == b {
                    return None;
                }
                // The head's cell is the first one not taken when dragging forwards.
                if b.col == 0 {
                    if b.line == a.line {
                        return None;
                    }
                    b = Point {
                        line: b.line - 1,
                        col: self.cols - 1,
                    };
                } else {
                    b.col -= 1;
                }
            }
            SelectKind::Words => {
                a.col = self.word_bounds(a).0;
                b.col = self.word_bounds(b).1;
            }
            SelectKind::Lines => {
                a.col = 0;
                b.col = self.cols - 1;
            }
        }
        Some((a, b))
    }

    /// Whether the view's cell is selected.
    pub fn is_selected(&self, range: Option<(Point, Point)>, p: Point) -> bool {
        range.is_some_and(|(a, b)| p >= a && p <= b)
    }

    /// The columns of the word at `p` (inclusive), as xterm.js's word separators split them: a blank is a word of
    /// its own.
    pub fn word_bounds(&self, p: Point) -> (usize, usize) {
        let Some(row) = self.line_at(p.line) else {
            return (p.col, p.col);
        };
        let sep = |c: char| c == ' ' || "()[]{}',\"`".contains(c);
        let at = row.cells.get(p.col).map_or(' ', |c| c.c);
        let same = |c: &Cell| {
            if sep(at) {
                c.c == at
            } else {
                !sep(c.c) || c.pen.has(flags::SPACER)
            }
        };
        let mut from = p.col;
        while from > 0 && same(&row.cells[from - 1]) {
            from -= 1;
        }
        let mut to = p.col;
        while to + 1 < row.cells.len() && same(&row.cells[to + 1]) {
            to += 1;
        }
        (from, to)
    }

    /// The selected text: lines that wrapped are joined, the rest end with a line break and lose trailing blanks.
    pub fn selection_text(&self) -> Option<String> {
        let (a, b) = self.selection_range()?;
        let mut out = String::new();
        let mut line = a.line;
        while line <= b.line {
            let Some(row) = self.line_at(line) else { break };
            let from = if line == a.line { a.col } else { 0 };
            let to = if line == b.line { b.col + 1 } else { self.cols };
            let last = line == b.line;
            let wraps = row.wrapped && !last;
            out.push_str(&row.text(from, to, !wraps));
            if !last && !wraps {
                out.push('\n');
            }
            line += 1;
        }
        Some(out)
    }

    /// The text of a view row (for links), trailing blanks kept, and each character's column.
    pub fn row_chars(&self, y: usize) -> Vec<(usize, char)> {
        self.view_row(y)
            .cells
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.pen.has(flags::SPACER))
            .map(|(i, c)| (i, c.c))
            .collect()
    }

    // Writing.

    fn line_index(&self, y: usize) -> usize {
        self.screen().lines.len() - self.rows + y
    }

    fn row_mut(&mut self, y: usize) -> &mut Row {
        let i = self.line_index(y);
        &mut self.screen_mut().lines[i]
    }

    /// Scrolls the region `top..bottom` up by `n`: lines leave at its top (into the history when the region starts
    /// at the screen's top on the normal screen) and blank ones come in at its bottom.
    fn scroll_up_in(&mut self, top: usize, bottom: usize, n: usize) {
        let n = n.min(bottom - top);
        let pen = self.cursor.pen;
        let cols = self.cols;
        let history = !self.modes.alt_screen && top == 0;
        for _ in 0..n {
            let first = self.line_index(top);
            let last = self.line_index(bottom - 1);
            let screen = self.screen_mut();
            if history {
                // The line stays where it is, now the history's last; a blank one is put in at the region's
                // bottom.
                screen.lines.insert(last + 1, Row::blank(cols, &pen));
            } else {
                screen.lines.remove(first);
                screen.lines.insert(last, Row::blank(cols, &pen));
            }
        }
        if history {
            let kept = self.normal.lines.len() - self.rows;
            if self.display_offset > 0 {
                self.display_offset = (self.display_offset + n).min(kept);
            }
            while self.normal.lines.len() > self.rows + SCROLLBACK {
                self.normal.lines.pop_front();
                self.dropped += 1;
            }
            self.display_offset = self.display_offset.min(self.history());
        }
    }

    fn scroll_down_in(&mut self, top: usize, bottom: usize, n: usize) {
        let n = n.min(bottom - top);
        let pen = self.cursor.pen;
        let cols = self.cols;
        for _ in 0..n {
            let first = self.line_index(top);
            let last = self.line_index(bottom - 1);
            let screen = self.screen_mut();
            screen.lines.remove(last);
            screen.lines.insert(first, Row::blank(cols, &pen));
        }
    }

    fn put(&mut self, c: char, width: usize) {
        let cols = self.cols;
        if self.cursor.wrap_next {
            if self.modes.autowrap {
                let y = self.cursor.y;
                self.row_mut(y).wrapped = true;
                self.cursor.x = 0;
                self.next_line();
            }
            self.cursor.wrap_next = false;
        }
        // A wide character that doesn't fit wraps first.
        if width == 2 && self.cursor.x + 1 >= cols {
            if !self.modes.autowrap {
                return;
            }
            let (x, y) = (self.cursor.x, self.cursor.y);
            let pen = self.cursor.pen;
            let row = self.row_mut(y);
            row.cells[x] = Cell::erased(&pen);
            row.wrapped = true;
            self.cursor.x = 0;
            self.next_line();
        }
        let (x, y) = (self.cursor.x, self.cursor.y);
        let pen = self.cursor.pen;
        let insert = self.modes.insert;
        let row = self.row_mut(y);
        if insert {
            for _ in 0..width {
                row.cells.insert(x, Cell::default());
                row.cells.pop();
            }
        }
        // Writing over half of a wide character leaves its other half blank.
        if row.cells[x].pen.has(flags::SPACER) && x > 0 {
            row.cells[x - 1] = Cell::erased(&pen);
        }
        if row.cells[x].pen.has(flags::WIDE) && x + 1 < cols {
            row.cells[x + 1] = Cell::erased(&pen);
        }
        let mut cell_pen = pen;
        if width == 2 {
            cell_pen.flags |= flags::WIDE;
        }
        row.cells[x] = Cell {
            c,
            extra: None,
            pen: cell_pen,
        };
        if width == 2 {
            let mut spacer = pen;
            spacer.flags |= flags::SPACER;
            if x + 2 < cols && row.cells[x + 2].pen.has(flags::SPACER) {
                row.cells[x + 2] = Cell::erased(&pen);
            }
            row.cells[x + 1] = Cell {
                c: ' ',
                extra: None,
                pen: spacer,
            };
        }
        if x + width >= cols {
            self.cursor.x = cols - 1;
            self.cursor.wrap_next = true;
        } else {
            self.cursor.x = x + width;
        }
    }

    /// A combining mark: on the character before the cursor.
    fn combine(&mut self, c: char) {
        let (mut x, y) = (self.cursor.x, self.cursor.y);
        if !self.cursor.wrap_next {
            if x == 0 {
                return;
            }
            x -= 1;
        }
        let row = self.row_mut(y);
        if row.cells[x].pen.has(flags::SPACER) && x > 0 {
            x -= 1;
        }
        let cell = &mut row.cells[x];
        let mut extra = cell.extra.take().map(String::from).unwrap_or_default();
        extra.push(c);
        cell.extra = Some(extra.into());
    }

    /// Down a line, scrolling at the region's bottom.
    fn next_line(&mut self) {
        if self.cursor.y + 1 == self.bottom {
            self.scroll_up_in(self.top, self.bottom, 1);
        } else if self.cursor.y + 1 < self.rows {
            self.cursor.y += 1;
        }
    }

    fn clear_cells(&mut self, y: usize, from: usize, to: usize) {
        let pen = self.cursor.pen;
        let row = self.row_mut(y);
        let to = to.min(row.cells.len());
        for cell in &mut row.cells[from.min(to)..to] {
            *cell = Cell::erased(&pen);
        }
        // Half a wide character left at either end.
        if from > 0 && from < to && row.cells[from - 1].pen.has(flags::WIDE) {
            row.cells[from - 1] = Cell::erased(&pen);
        }
        if to < row.cells.len() && row.cells[to].pen.has(flags::SPACER) {
            row.cells[to] = Cell::erased(&pen);
        }
    }

    fn clear_row(&mut self, y: usize) {
        let cols = self.cols;
        self.clear_cells(y, 0, cols);
        self.row_mut(y).wrapped = false;
    }

    fn origin_top(&self) -> usize {
        if self.modes.origin { self.top } else { 0 }
    }

    fn goto_xy(&mut self, x: usize, y: usize) {
        let (top, bottom) = if self.modes.origin {
            (self.top, self.bottom)
        } else {
            (0, self.rows)
        };
        self.cursor.x = x.min(self.cols - 1);
        self.cursor.y = (top + y).min(bottom - 1);
        self.cursor.wrap_next = false;
    }

    fn reply(&mut self, s: &str) {
        self.replies.extend_from_slice(s.as_bytes());
    }

    fn enter_alt(&mut self, save: bool) {
        if self.modes.alt_screen {
            return;
        }
        if save {
            self.normal.saved = Some(self.cursor.clone());
        }
        self.modes.alt_screen = true;
        let pen = Pen::default();
        let (cols, rows) = (self.cols, self.rows);
        self.alt.lines = (0..rows).map(|_| Row::blank(cols, &pen)).collect();
        self.display_offset = 0;
        self.selection = None;
    }

    fn leave_alt(&mut self, restore: bool) {
        if !self.modes.alt_screen {
            return;
        }
        self.modes.alt_screen = false;
        if restore && let Some(c) = self.normal.saved.clone() {
            self.cursor = c;
            self.cursor.y = self.cursor.y.min(self.rows - 1);
        }
        self.display_offset = 0;
        self.selection = None;
    }

    fn private_mode(&mut self, mode: PrivateMode, on: bool) {
        let PrivateMode::Named(m) = mode else {
            // 9: X10 mouse; 1005: UTF-8 mouse; 47 and 1047: the alternate screen.
            match mode.raw() {
                9 => self.modes.mouse = if on { MouseMode::Press } else { MouseMode::Off },
                1005 => {
                    self.modes.mouse_encoding = if on {
                        MouseEncoding::Utf8
                    } else {
                        MouseEncoding::Default
                    }
                }
                47 | 1047 => {
                    if on {
                        self.enter_alt(false)
                    } else {
                        self.leave_alt(false)
                    }
                }
                _ => {}
            }
            return;
        };
        match m {
            NamedPrivateMode::CursorKeys => self.modes.app_cursor = on,
            NamedPrivateMode::Origin => {
                self.modes.origin = on;
                self.goto_xy(0, 0);
            }
            NamedPrivateMode::LineWrap => self.modes.autowrap = on,
            NamedPrivateMode::BlinkingCursor => self.cursor_blinking = on,
            NamedPrivateMode::ShowCursor => self.modes.show_cursor = on,
            NamedPrivateMode::ReportMouseClicks => {
                self.modes.mouse = if on { MouseMode::Click } else { MouseMode::Off }
            }
            NamedPrivateMode::ReportCellMouseMotion => {
                self.modes.mouse = if on { MouseMode::Drag } else { MouseMode::Off }
            }
            NamedPrivateMode::ReportAllMouseMotion => {
                self.modes.mouse = if on {
                    MouseMode::Motion
                } else {
                    MouseMode::Off
                }
            }
            NamedPrivateMode::ReportFocusInOut => self.modes.focus_events = on,
            NamedPrivateMode::SgrMouse => {
                self.modes.mouse_encoding = if on {
                    MouseEncoding::Sgr
                } else {
                    MouseEncoding::Default
                }
            }
            NamedPrivateMode::SwapScreenAndSetRestoreCursor => {
                if on {
                    self.enter_alt(true);
                } else {
                    self.leave_alt(true);
                }
            }
            NamedPrivateMode::BracketedPaste => self.modes.bracketed_paste = on,
            _ => {}
        }
    }

    fn private_mode_state(&self, mode: PrivateMode) -> u8 {
        let set = |b: bool| if b { 1 } else { 2 };
        match mode {
            PrivateMode::Named(m) => match m {
                NamedPrivateMode::CursorKeys => set(self.modes.app_cursor),
                NamedPrivateMode::Origin => set(self.modes.origin),
                NamedPrivateMode::LineWrap => set(self.modes.autowrap),
                NamedPrivateMode::BlinkingCursor => set(self.cursor_blinking),
                NamedPrivateMode::ShowCursor => set(self.modes.show_cursor),
                NamedPrivateMode::ReportMouseClicks => set(self.modes.mouse == MouseMode::Click),
                NamedPrivateMode::ReportCellMouseMotion => set(self.modes.mouse == MouseMode::Drag),
                NamedPrivateMode::ReportAllMouseMotion => {
                    set(self.modes.mouse == MouseMode::Motion)
                }
                NamedPrivateMode::ReportFocusInOut => set(self.modes.focus_events),
                NamedPrivateMode::SgrMouse => set(self.modes.mouse_encoding == MouseEncoding::Sgr),
                NamedPrivateMode::SwapScreenAndSetRestoreCursor => set(self.modes.alt_screen),
                NamedPrivateMode::BracketedPaste => set(self.modes.bracketed_paste),
                _ => 0,
            },
            PrivateMode::Unknown(_) => 0,
        }
    }
}

fn paint_of(c: Color) -> Paint {
    match c {
        Color::Named(n) => match n as usize {
            i @ 0..=15 => Paint::Indexed(i as u8),
            _ => Paint::Default,
        },
        Color::Indexed(i) => Paint::Indexed(i),
        Color::Spec(Rgb { r, g, b }) => Paint::Rgb(r, g, b),
    }
}

impl Handler for State {
    fn set_title(&mut self, title: Option<String>) {
        self.title = title;
    }

    fn set_cursor_style(&mut self, style: Option<CursorStyle>) {
        let style = style.unwrap_or(CursorStyle {
            shape: CursorShape::Block,
            blinking: true,
        });
        self.cursor_shape = style.shape;
        self.cursor_blinking = style.blinking;
    }

    fn set_cursor_shape(&mut self, shape: CursorShape) {
        self.cursor_shape = shape;
    }

    fn input(&mut self, c: char) {
        let c = self.cursor.charsets[self.cursor.charset as usize].map(c);
        match c.width() {
            Some(0) => self.combine(c),
            Some(w) => self.put(c, w.min(2)),
            None => {}
        }
    }

    fn goto(&mut self, line: i32, col: usize) {
        self.goto_xy(col, line.max(0) as usize);
    }

    fn goto_line(&mut self, line: i32) {
        let x = self.cursor.x;
        self.goto_xy(x, line.max(0) as usize);
    }

    fn goto_col(&mut self, col: usize) {
        self.cursor.x = col.min(self.cols - 1);
        self.cursor.wrap_next = false;
    }

    fn insert_blank(&mut self, n: usize) {
        let (x, y) = (self.cursor.x, self.cursor.y);
        let pen = self.cursor.pen;
        let cols = self.cols;
        let row = self.row_mut(y);
        let n = n.min(cols - x);
        for _ in 0..n {
            row.cells.insert(x, Cell::erased(&pen));
        }
        row.cells.truncate(cols);
        self.cursor.wrap_next = false;
    }

    fn move_up(&mut self, n: usize) {
        let top = if self.cursor.y >= self.top {
            self.top
        } else {
            0
        };
        self.cursor.y = self.cursor.y.saturating_sub(n).max(top);
        self.cursor.wrap_next = false;
    }

    fn move_down(&mut self, n: usize) {
        let bottom = if self.cursor.y < self.bottom {
            self.bottom
        } else {
            self.rows
        };
        self.cursor.y = (self.cursor.y + n).min(bottom - 1);
        self.cursor.wrap_next = false;
    }

    fn identify_terminal(&mut self, intermediate: Option<char>) {
        // xterm.js's answers: VT100 with advanced video, and its secondary attributes.
        match intermediate {
            None => self.reply("\x1b[?1;2c"),
            Some('>') => self.reply("\x1b[>0;276;0c"),
            _ => {}
        }
    }

    fn device_status(&mut self, n: usize) {
        match n {
            5 => self.reply("\x1b[0n"),
            6 => {
                let (x, y) = (
                    self.cursor.x.min(self.cols - 1),
                    // Origin mode with the cursor restored above the region.
                    self.cursor.y.saturating_sub(self.origin_top()),
                );
                self.reply(&format!("\x1b[{};{}R", y + 1, x + 1));
            }
            _ => {}
        }
    }

    fn move_forward(&mut self, n: usize) {
        self.cursor.x = (self.cursor.x + n).min(self.cols - 1);
        self.cursor.wrap_next = false;
    }

    fn move_backward(&mut self, n: usize) {
        self.cursor.x = self.cursor.x.min(self.cols - 1).saturating_sub(n);
        self.cursor.wrap_next = false;
    }

    fn move_down_and_cr(&mut self, n: usize) {
        self.move_down(n);
        self.cursor.x = 0;
    }

    fn move_up_and_cr(&mut self, n: usize) {
        self.move_up(n);
        self.cursor.x = 0;
    }

    fn put_tab(&mut self, count: u16) {
        for _ in 0..count {
            let mut x = self.cursor.x + 1;
            while x < self.cols && !self.tabs[x] {
                x += 1;
            }
            self.cursor.x = x.min(self.cols - 1);
        }
        self.cursor.wrap_next = false;
    }

    fn backspace(&mut self) {
        if self.cursor.wrap_next {
            self.cursor.wrap_next = false;
        } else if self.cursor.x > 0 {
            self.cursor.x -= 1;
        }
    }

    fn carriage_return(&mut self) {
        self.cursor.x = 0;
        self.cursor.wrap_next = false;
    }

    fn linefeed(&mut self) {
        self.next_line();
        self.cursor.wrap_next = false;
        if self.modes.newline {
            self.cursor.x = 0;
        }
    }

    fn bell(&mut self) {}

    fn substitute(&mut self) {
        self.input('?');
    }

    fn newline(&mut self) {
        self.linefeed();
        self.cursor.x = 0;
    }

    fn set_horizontal_tabstop(&mut self) {
        let x = self.cursor.x.min(self.cols - 1);
        self.tabs[x] = true;
    }

    fn scroll_up(&mut self, n: usize) {
        self.scroll_up_in(self.top, self.bottom, n);
    }

    fn scroll_down(&mut self, n: usize) {
        self.scroll_down_in(self.top, self.bottom, n);
    }

    fn insert_blank_lines(&mut self, n: usize) {
        if self.cursor.y >= self.top && self.cursor.y < self.bottom {
            self.scroll_down_in(self.cursor.y, self.bottom, n);
            self.cursor.x = 0;
            self.cursor.wrap_next = false;
        }
    }

    fn delete_lines(&mut self, n: usize) {
        if self.cursor.y >= self.top && self.cursor.y < self.bottom {
            // Not into the history, even at the screen's top.
            let (y, bottom) = (self.cursor.y, self.bottom);
            let pen = self.cursor.pen;
            let cols = self.cols;
            for _ in 0..n.min(bottom - y) {
                let first = self.line_index(y);
                let last = self.line_index(bottom - 1);
                let screen = self.screen_mut();
                screen.lines.remove(first);
                screen.lines.insert(last, Row::blank(cols, &pen));
            }
            self.cursor.x = 0;
            self.cursor.wrap_next = false;
        }
    }

    fn erase_chars(&mut self, n: usize) {
        let (x, y) = (self.cursor.x.min(self.cols - 1), self.cursor.y);
        self.clear_cells(y, x, x + n.max(1));
        self.cursor.wrap_next = false;
    }

    fn delete_chars(&mut self, n: usize) {
        let (x, y) = (self.cursor.x.min(self.cols - 1), self.cursor.y);
        let pen = self.cursor.pen;
        let cols = self.cols;
        let row = self.row_mut(y);
        let n = n.min(cols - x);
        row.cells.drain(x..x + n);
        row.cells.resize(cols, Cell::erased(&pen));
        self.cursor.wrap_next = false;
    }

    fn move_backward_tabs(&mut self, count: u16) {
        for _ in 0..count {
            let mut x = self.cursor.x.min(self.cols - 1);
            while x > 0 {
                x -= 1;
                if self.tabs[x] {
                    break;
                }
            }
            self.cursor.x = x;
        }
        self.cursor.wrap_next = false;
    }

    fn move_forward_tabs(&mut self, count: u16) {
        self.put_tab(count);
    }

    fn save_cursor_position(&mut self) {
        let c = self.cursor.clone();
        self.screen_mut().saved = Some(c);
    }

    fn restore_cursor_position(&mut self) {
        let saved = self.screen().saved.clone().unwrap_or_default();
        self.cursor = saved;
        self.cursor.y = self.cursor.y.min(self.rows - 1);
        self.cursor.x = self.cursor.x.min(self.cols - 1);
    }

    fn clear_line(&mut self, mode: LineClearMode) {
        let (x, y) = (self.cursor.x.min(self.cols - 1), self.cursor.y);
        let cols = self.cols;
        match mode {
            LineClearMode::Right => self.clear_cells(y, x, cols),
            LineClearMode::Left => self.clear_cells(y, 0, x + 1),
            LineClearMode::All => self.clear_cells(y, 0, cols),
        }
        if !matches!(mode, LineClearMode::Left) {
            self.row_mut(y).wrapped = false;
        }
        self.cursor.wrap_next = false;
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        let (x, y) = (self.cursor.x.min(self.cols - 1), self.cursor.y);
        let (cols, rows) = (self.cols, self.rows);
        match mode {
            ClearMode::Below => {
                self.clear_cells(y, x, cols);
                self.row_mut(y).wrapped = false;
                for r in y + 1..rows {
                    self.clear_row(r);
                }
            }
            ClearMode::Above => {
                for r in 0..y {
                    self.clear_row(r);
                }
                self.clear_cells(y, 0, x + 1);
            }
            ClearMode::All => {
                // xterm.js scrolls the screen's lines into the history first when they aren't all blank.
                if !self.modes.alt_screen {
                    let blank = |r: &Row| {
                        r.cells
                            .iter()
                            .all(|c| c.c == ' ' && c.pen.bg == Paint::Default)
                    };
                    let start = self.line_index(0);
                    let used = (0..rows)
                        .rev()
                        .find(|r| !blank(&self.normal.lines[start + r]))
                        .map_or(0, |r| r + 1);
                    if used > 0 {
                        self.scroll_up_in(0, rows, used);
                    }
                }
                for r in 0..rows {
                    self.clear_row(r);
                }
            }
            ClearMode::Saved => {
                if !self.modes.alt_screen {
                    let keep = self.rows;
                    let drop = self.normal.lines.len() - keep;
                    self.normal.lines.drain(..drop);
                    self.dropped += drop as u64;
                    self.display_offset = 0;
                }
            }
        }
        self.selection = None;
    }

    fn clear_tabs(&mut self, mode: TabulationClearMode) {
        match mode {
            TabulationClearMode::Current => {
                let x = self.cursor.x.min(self.cols - 1);
                self.tabs[x] = false;
            }
            TabulationClearMode::All => self.tabs.iter_mut().for_each(|t| *t = false),
        }
    }

    fn set_tabs(&mut self, interval: u16) {
        let i = interval.max(1) as usize;
        self.tabs = (0..self.cols).map(|c| c % i == 0 && c != 0).collect();
    }

    fn reset_state(&mut self) {
        let (cols, rows, palette) = (self.cols, self.rows, self.palette.clone());
        let mut fresh = Term::new(cols, rows);
        fresh.state.palette = palette;
        fresh.state.dropped = self.dropped;
        *self = fresh.state;
    }

    fn reverse_index(&mut self) {
        if self.cursor.y == self.top {
            self.scroll_down_in(self.top, self.bottom, 1);
        } else if self.cursor.y > 0 {
            self.cursor.y -= 1;
        }
        self.cursor.wrap_next = false;
    }

    fn terminal_attribute(&mut self, attr: Attr) {
        let p = &mut self.cursor.pen;
        let mut set = |f: u16, on: bool| {
            if on { p.flags |= f } else { p.flags &= !f }
        };
        match attr {
            Attr::Reset => {
                *p = Pen::default();
            }
            Attr::Bold => set(flags::BOLD, true),
            Attr::Dim => set(flags::DIM, true),
            Attr::Italic => set(flags::ITALIC, true),
            Attr::Underline
            | Attr::DoubleUnderline
            | Attr::Undercurl
            | Attr::DottedUnderline
            | Attr::DashedUnderline => set(flags::UNDERLINE, true),
            Attr::Reverse => set(flags::INVERSE, true),
            Attr::Hidden => set(flags::HIDDEN, true),
            Attr::Strike => set(flags::STRIKE, true),
            Attr::CancelBold => set(flags::BOLD, false),
            Attr::CancelBoldDim => {
                set(flags::BOLD, false);
                set(flags::DIM, false);
            }
            Attr::CancelItalic => set(flags::ITALIC, false),
            Attr::CancelUnderline => set(flags::UNDERLINE, false),
            Attr::CancelReverse => set(flags::INVERSE, false),
            Attr::CancelHidden => set(flags::HIDDEN, false),
            Attr::CancelStrike => set(flags::STRIKE, false),
            Attr::Foreground(c) => p.fg = paint_of(c),
            Attr::Background(c) => p.bg = paint_of(c),
            Attr::BlinkSlow | Attr::BlinkFast | Attr::CancelBlink | Attr::UnderlineColor(_) => {}
        }
    }

    fn set_mode(&mut self, mode: Mode) {
        match mode {
            Mode::Named(NamedMode::Insert) => self.modes.insert = true,
            Mode::Named(NamedMode::LineFeedNewLine) => self.modes.newline = true,
            Mode::Unknown(_) => {}
        }
    }

    fn unset_mode(&mut self, mode: Mode) {
        match mode {
            Mode::Named(NamedMode::Insert) => self.modes.insert = false,
            Mode::Named(NamedMode::LineFeedNewLine) => self.modes.newline = false,
            Mode::Unknown(_) => {}
        }
    }

    fn report_mode(&mut self, mode: Mode) {
        let state = match mode {
            Mode::Named(NamedMode::Insert) => {
                if self.modes.insert {
                    1
                } else {
                    2
                }
            }
            Mode::Named(NamedMode::LineFeedNewLine) => {
                if self.modes.newline {
                    1
                } else {
                    2
                }
            }
            Mode::Unknown(_) => 0,
        };
        self.reply(&format!("\x1b[{};{}$y", mode.raw(), state));
    }

    fn set_private_mode(&mut self, mode: PrivateMode) {
        self.private_mode(mode, true);
    }

    fn unset_private_mode(&mut self, mode: PrivateMode) {
        self.private_mode(mode, false);
    }

    fn report_private_mode(&mut self, mode: PrivateMode) {
        let state = self.private_mode_state(mode);
        self.reply(&format!("\x1b[?{};{}$y", mode.raw(), state));
    }

    fn set_scrolling_region(&mut self, top: usize, bottom: Option<usize>) {
        let bottom = bottom.unwrap_or(self.rows).min(self.rows);
        let top = top.max(1) - 1;
        if top + 1 >= bottom {
            return;
        }
        self.top = top;
        self.bottom = bottom;
        self.goto_xy(0, 0);
    }

    fn set_keypad_application_mode(&mut self) {
        self.modes.app_keypad = true;
    }

    fn unset_keypad_application_mode(&mut self) {
        self.modes.app_keypad = false;
    }

    fn set_active_charset(&mut self, index: CharsetIndex) {
        self.cursor.charset = index;
    }

    fn configure_charset(&mut self, index: CharsetIndex, charset: StandardCharset) {
        self.cursor.charsets[index as usize] = charset;
    }

    fn set_color(&mut self, index: usize, color: Rgb) {
        self.palette.set(index, Some(color));
        self.dirty = true;
    }

    fn dynamic_color_sequence(&mut self, prefix: String, index: usize, terminator: &str) {
        let Some(c) = self.palette.get(index) else {
            return;
        };
        let reply = format!(
            "\x1b]{prefix};rgb:{0:02x}{0:02x}/{1:02x}{1:02x}/{2:02x}{2:02x}{terminator}",
            c.r, c.g, c.b
        );
        self.reply(&reply);
    }

    fn reset_color(&mut self, index: usize) {
        self.palette.set(index, None);
        self.dirty = true;
    }

    fn clipboard_store(&mut self, _clipboard: u8, base64: &[u8]) {
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(base64)
            && let Ok(text) = String::from_utf8(bytes)
        {
            self.clipboard = Some(text);
        }
    }

    fn decaln(&mut self) {
        for y in 0..self.rows {
            let row = self.row_mut(y);
            for cell in &mut row.cells {
                *cell = Cell {
                    c: 'E',
                    ..Cell::default()
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(cols: usize, rows: usize, input: &str) -> Term {
        let mut t = Term::new(cols, rows);
        t.advance(input.as_bytes());
        t
    }

    fn screen(t: &Term) -> Vec<String> {
        (0..t.rows())
            .map(|y| t.view_row(y).text(0, t.cols(), true))
            .collect()
    }

    #[test]
    fn writes_wraps_and_scrolls_into_the_history() {
        let t = term(5, 2, "hello world\r\nab");
        assert_eq!(screen(&t), ["d", "ab"]);
        assert_eq!(t.history(), 2);
        assert!(!t.view_row(0).wrapped);
        let mut t = t;
        t.scroll_display(5);
        assert_eq!(t.display_offset(), 2);
        assert_eq!(t.view_row(0).text(0, 5, true), "hello");
        assert!(t.view_row(0).wrapped && t.view_row(1).wrapped);
    }

    #[test]
    fn colours_and_attributes() {
        let t = term(
            10,
            1,
            "\x1b[1;31mA\x1b[0;38;5;200;48;2;1;2;3mB\x1b[7mC\x1b[mD",
        );
        let c = &t.view_row(0).cells;
        assert_eq!(c[0].pen.fg, Paint::Indexed(1));
        assert!(c[0].pen.has(flags::BOLD));
        assert_eq!(c[1].pen.fg, Paint::Indexed(200));
        assert_eq!(c[1].pen.bg, Paint::Rgb(1, 2, 3));
        assert!(c[2].pen.has(flags::INVERSE));
        assert_eq!(c[3].pen, Pen::default());
    }

    #[test]
    fn moves_erases_and_inserts() {
        let t = term(
            6,
            3,
            "abcdef\x1b[2;3Hxy\x1b[1;2H\x1b[K\x1b[3;1Hqrs\x1b[1G\x1b[2@",
        );
        assert_eq!(screen(&t), ["a", "  xy", "  qrs"]);
        let t = term(6, 2, "abcdef\x1b[1;2H\x1b[2P\x1b[2;1Hzz\x1b[1;1H\x1b[J");
        assert_eq!(screen(&t), ["", ""]);
        let t = term(6, 2, "abcdef\x1b[1;3H\x1b[1X");
        assert_eq!(screen(&t), ["ab def", ""]);
    }

    #[test]
    fn wide_characters_take_two_cells_and_wrap_whole() {
        let t = term(5, 2, "ab日本c");
        assert_eq!(screen(&t), ["ab日", "本c"]);
        assert!(t.view_row(0).cells[2].pen.has(flags::WIDE));
        assert!(t.view_row(0).cells[3].pen.has(flags::SPACER));
        assert_eq!(t.cursor(), (3, 1));
        let t = term(4, 1, "e\u{301}x");
        assert_eq!(t.view_row(0).text(0, 4, true), "e\u{301}x");
    }

    #[test]
    fn the_scrolling_region_and_the_alternate_screen() {
        let t = term(3, 4, "1\r\n2\r\n3\r\n4\x1b[2;3r\x1b[3;1H\n\nx");
        assert_eq!(screen(&t), ["1", "", "x", "4"]);
        assert_eq!(t.history(), 0);
        let mut t = term(3, 2, "ab\x1b[?1049hzz");
        assert!(t.modes.alt_screen);
        // The cursor stays where it was.
        assert_eq!(screen(&t), ["  z", "z"]);
        t.advance(b"\x1b[?1049l");
        assert_eq!(screen(&t), ["ab", ""]);
        assert_eq!(t.cursor(), (2, 0));
    }

    #[test]
    fn answers_the_program() {
        let mut t = term(
            10,
            3,
            "\x1b[c\x1b[>c\x1b[2;4H\x1b[6n\x1b]11;?\x07\x1b[?2004$p",
        );
        assert_eq!(
            String::from_utf8(t.take_replies()).unwrap(),
            "\x1b[?1;2c\x1b[>0;276;0c\x1b[2;4R\x1b]11;rgb:0b0b/0b0b/0e0e\x07\x1b[?2004;2$y"
        );
        t.advance(b"\x1b]52;c;aGk=\x07");
        assert_eq!(t.take_clipboard().as_deref(), Some("hi"));
    }

    #[test]
    fn modes_the_view_needs() {
        let t = term(
            4,
            2,
            "\x1b[?1h\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[?25l\x1b[?1004h",
        );
        assert!(t.modes.app_cursor && t.modes.bracketed_paste && t.modes.focus_events);
        assert!(!t.modes.show_cursor);
        assert_eq!(t.modes.mouse, MouseMode::Drag);
        assert_eq!(t.modes.mouse_encoding, MouseEncoding::Sgr);
    }

    #[test]
    fn line_drawing_charset() {
        let t = term(4, 1, "\x1b(0lqk\x1b(Bq");
        assert_eq!(t.view_row(0).text(0, 4, true), "┌─┐q");
    }

    #[test]
    fn selects_and_copies() {
        let mut t = term(8, 3, "one two\r\nthree four");
        // A drag from the "t" of two to after "thr".
        let p = t.point_at(4, 0);
        t.select_start(p, SelectKind::Chars);
        let p = t.point_at(3, 1);
        t.select_to(p);
        assert_eq!(t.selection_text().as_deref(), Some("two\nthr"));
        // A wrapped line is joined.
        let p = t.point_at(6, 1);
        t.select_start(p, SelectKind::Chars);
        let p = t.point_at(2, 2);
        t.select_to(p);
        assert_eq!(t.selection_text().as_deref(), Some("four"));
        let p = t.point_at(1, 0);
        t.select_start(p, SelectKind::Words);
        assert_eq!(t.selection_text().as_deref(), Some("one"));
        let p = t.point_at(1, 1);
        t.select_start(p, SelectKind::Lines);
        assert_eq!(t.selection_text().as_deref(), Some("three fo"));
        // A click alone selects nothing.
        let p = t.point_at(1, 0);
        t.select_start(p, SelectKind::Chars);
        assert_eq!(t.selection_text(), None);
    }

    /// A program on the alternate screen (vim, less) gives the shell its cursor back as it goes.
    #[test]
    fn a_saved_cursor_stays_on_a_screen_made_smaller() {
        let mut t = term(80, 24, "\x1b[24;80H\x1b[?1049h");
        t.resize(40, 10);
        t.advance(b"\x1b[?1049lx");
        assert_eq!(screen(&t)[9], format!("{}x", " ".repeat(39)));
        // Saved with its line full, then made wider: what's next goes after it, not on the next line.
        let mut t = term(3, 2, "abc\x1b[?1049h");
        t.resize(6, 2);
        t.advance(b"\x1b[?1049lx");
        assert_eq!(screen(&t), ["abx", ""]);
        // As a cursor the shell saved itself.
        let mut t = term(80, 24, "\x1b[24;80H\x1b7");
        t.resize(2, 1);
        t.advance(b"\x1b8xy");
    }

    /// A cursor saved above a region set since, in origin mode: at the region's top, as places are counted from it.
    #[test]
    fn the_cursors_place_is_told_above_its_region() {
        let mut t = term(10, 6, "\x1b7\x1b[4;6r\x1b[?6h\x1b8\x1b[6n");
        assert_eq!(t.take_replies(), b"\x1b[1;1R");
    }

    #[test]
    fn resizes() {
        let mut t = term(4, 3, "a\r\nb\r\nc");
        t.resize(6, 2);
        assert_eq!(screen(&t), ["b", "c"]);
        assert_eq!(t.cursor(), (1, 1));
        t.resize(6, 3);
        assert_eq!(screen(&t), ["a", "b", "c"]);
        assert_eq!(t.cursor(), (1, 2));
        t.resize(3, 4);
        assert_eq!(screen(&t), ["a", "b", "c", ""]);
    }

    #[test]
    fn clear_keeps_what_was_on_the_screen_in_the_history() {
        let t = term(4, 2, "ab\r\ncd\x1b[H\x1b[2J");
        assert_eq!(screen(&t), ["", ""]);
        assert_eq!(t.history(), 2);
    }

    #[test]
    fn a_synchronized_update_is_drawn_at_its_end() {
        let mut t = term(4, 1, "\x1b[?2026hab");
        assert_eq!(screen(&t), [""]);
        t.advance(b"\x1b[?2026l");
        assert_eq!(screen(&t), ["ab"]);
        t.advance(b"\x1b[?2026hcd");
        t.flush_sync();
        assert_eq!(screen(&t), ["abcd"]);
    }
}
