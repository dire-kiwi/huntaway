//! A task's terminal: a shell in its worktree, or a tool that opens in one, which its host keeps in tmux while the app
//! comes and goes (apps/web/src/components/task/Terminal.tsx, terminalTools.ts).

use std::time::Duration;

use alacritty_terminal::term::TermMode;
use huntaway_client::model::{Task, TerminalTool};
use huntaway_client::{Channel, Door, Heard, Said};
use rune::tok::TextStyle;
use rune::{Cursor, Drag, El, Ime, ImePurpose, Key, KeyEvent, Phase, PointerButton, PointerEvent, Tx, WheelEvent, col, el, row, spacer, text};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::icons;
use crate::reads::Got;
use crate::state::{State, TaskRef};
use crate::task::{self, Tab};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::vt::{self, Face, Screen, Size};
use crate::vt_input::{self, Button, Does};

pub const SCREEN: &str = "terminal/screen";
const LETTERS: f32 = 13.0;
const LINE: f32 = 1.28;
pub const STATUS: &str = "terminal.status";
const LOST: &str = "Can't reach the terminal";
const RETRIES: u32 = 6;
/// How long a connection has to hold for the next loss to count as the first.
const HOLDS: i64 = 5000;
const BLINK: i64 = 600;
/// A tool's host ends it when no board has said for so long that it is open (`TOOL_LEASE_MS`), so it is said more often.
const ALIVE: i64 = 30_000;
/// Rows that one step of a wheel is worth.
const STEP: f32 = 3.0;

/// A terminal of a task's: its shell, or a tool by its id.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Of {
    task: TaskRef,
    tool: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Conn {
    Connecting,
    Open,
    Ended,
    Lost(String),
}

/// A terminal that was looked at while its task is open: it stays connected behind the other tabs.
struct Pane {
    of: Of,
    /// Once it has been laid out, so its first size is its own.
    screen: Option<Screen>,
    conn: Conn,
    channel: Option<Channel>,
    retries: u32,
    retry_at: Option<i64>,
    /// When the connection will have held.
    holds_at: Option<i64>,
    /// The host was told the size again with the first of what the program wrote.
    sized: bool,
    /// It was on screen at the last poll.
    was_shown: bool,
    focused: bool,
    blink_from: i64,
    pressed: Option<Button>,
    /// Text is being selected.
    selects: bool,
    last: Option<(u16, u16)>,
    /// Part of a step of the wheel.
    wheel: f32,
}

#[derive(Default)]
pub struct Ui {
    panes: Vec<Pane>,
    /// The tools that are open, whatever task is.
    open: Vec<Of>,
    alive_at: Option<i64>,
}

/// `terminal.status`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Status {
    available: bool,
    running: bool,
    cwd: Option<String>,
    reason: Option<String>,
}

impl Of {
    fn payload(&self) -> Value {
        json!({ "task_id": self.task.id, "tool": self.tool })
    }

    fn tab(&self) -> Tab {
        self.tool.clone().map_or(Tab::Terminal, Tab::Tool)
    }
}

impl Pane {
    fn new(of: Of) -> Self {
        Self {
            of,
            screen: None,
            conn: Conn::Connecting,
            channel: None,
            retries: 0,
            retry_at: None,
            holds_at: None,
            sized: false,
            was_shown: false,
            focused: false,
            blink_from: 0,
            pressed: None,
            selects: false,
            last: None,
            wheel: 0.0,
        }
    }

    fn write(&self, bytes: Vec<u8>) {
        if let Some(channel) = self.channel.as_ref().filter(|_| !bytes.is_empty()) {
            channel.say(Said::Bytes(bytes));
        }
    }

    fn say(&self, what: &Value) {
        if let Some(channel) = &self.channel {
            channel.say(Said::Text(what.to_string()));
        }
    }

    fn say_size(&self) {
        if let Some(Size { cols, rows }) = self.screen.as_ref().map(Screen::size) {
            self.say(&json!({ "type": "resize", "cols": cols, "rows": rows }));
        }
    }

    fn mode(&self) -> TermMode {
        self.screen.as_ref().map_or(TermMode::NONE, Screen::mode)
    }

    /// Something was typed: the cursor shows, where the program writes.
    fn typed(&mut self, bytes: Vec<u8>) {
        self.blink_from = crate::now();
        if let Some(screen) = &mut self.screen {
            screen.unselect();
            screen.show_end();
        }
        self.write(bytes);
    }

    fn lost(&mut self, why: &str, now: i64) {
        let why = if why.is_empty() { LOST } else { why };
        (self.channel, self.holds_at) = (None, None);
        if self.retries >= RETRIES {
            self.conn = Conn::Lost(why.to_owned());
            return;
        }
        self.retries += 1;
        self.conn = Conn::Connecting;
        self.retry_at = Some(now + (250_i64 << self.retries).min(2000));
    }

    /// Whether the cursor is drawn: filled, hollow, or nothing while it blinks. And when that will be another.
    fn cursor(&self, looked_at: bool, now: i64) -> (Option<bool>, Option<i64>) {
        if self.conn != Conn::Open {
            return (None, None);
        }
        if !self.focused || !looked_at {
            return (Some(false), None);
        }
        let turn = (now - self.blink_from).max(0) / BLINK;
        ((turn % 2 == 0).then_some(true), Some(self.blink_from + (turn + 1) * BLINK))
    }
}

impl Ui {
    fn pane(&mut self, of: &Of) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.of == *of)
    }

    /// As if the time to try again had come.
    #[cfg(test)]
    pub fn hurry(&mut self) {
        for pane in &mut self.panes {
            pane.retry_at = pane.retry_at.map(|_| 0);
        }
    }

    /// What the terminals of the open task show.
    #[cfg(test)]
    pub fn text(&self) -> String {
        self.panes.iter().filter_map(|p| p.screen.as_ref()).map(Screen::text).collect()
    }
}

/// How a scene's terminal stands.
pub enum Shown {
    Open,
    Ended,
    Lost(&'static str),
}

/// Puts a terminal there that nothing is behind, for the scenes.
pub fn put(s: &mut State, t: &TaskRef, tool: Option<&str>, wrote: &str, how: Shown) {
    let mut pane = Pane::new(Of { task: t.clone(), tool: tool.map(str::to_owned) });
    let mut screen = Screen::new(Size { cols: 120, rows: 40 }, face());
    screen.feed(wrote.as_bytes());
    pane.screen = Some(screen);
    pane.conn = match how {
        Shown::Open => Conn::Open,
        Shown::Ended => Conn::Ended,
        Shown::Lost(why) => Conn::Lost(why.to_owned()),
    };
    s.terminals.panes.retain(|p| p.of != pane.of);
    s.terminals.panes.push(pane);
}

/// The tools of a task's host, as Settings has them.
pub fn tools<'a>(s: &'a State, t: &TaskRef) -> &'a [TerminalTool] {
    s.host(&t.host).map_or(&[], |h| &h.settings.terminal_tools)
}

pub fn is_open(s: &State, t: &TaskRef, tool: &str) -> bool {
    s.terminals.open.iter().any(|of| of.task == *t && of.tool.as_deref() == Some(tool))
}

/// Opens a tool in a terminal of its own, or shows the one it is in.
pub fn open_tool(s: &mut State, t: &TaskRef, tool: &str) {
    if !is_open(s, t, tool) {
        s.terminals.open.push(Of { task: t.clone(), tool: Some(tool.to_owned()) });
        s.terminals.alive_at = None;
    }
    show(s, Tab::Tool(tool.to_owned()));
}

/// Shows a terminal, which wants the room of the whole window.
pub fn show(s: &mut State, tab: Tab) {
    s.beside = false;
    s.task.tab = Some(tab);
}

/// The terminal that is on screen.
fn shown(s: &State) -> Option<Of> {
    let t = s.open.as_ref()?;
    let tool = match task::shown(s, s.task(t)?) {
        Tab::Terminal => None,
        Tab::Tool(id) => Some(id),
        _ => return None,
    };
    Some(Of { task: t.clone(), tool })
}

fn status(s: &State, of: &Of) -> Got<Status> {
    s.read_as(&of.task.host, STATUS, of.payload(), None)
}

/// Ends a terminal's session on its host.
fn kill(s: &mut State, of: &Of, then: impl FnOnce(&mut State) + 'static) {
    let Some(client) = &s.client else { return };
    let answer = client.call(&of.task.host, "terminal.kill", of.payload());
    s.when(answer, |s, answer, _| {
        if let Err(why) = answer {
            s.say(format!("Couldn't end the terminal: {}", why.text));
        }
        then(s);
    });
}

/// Ends a tool and takes its tab away.
fn end_tool(s: &mut State, of: &Of) {
    s.terminals.open.retain(|open| open != of);
    s.terminals.panes.retain(|p| p.of != *of);
    if s.open.as_ref() == Some(&of.task) && s.task.tab.as_ref() == Some(&of.tab()) {
        s.task.tab = Some(Tab::Thread);
    }
    kill(s, of, |_| {});
}

/// A new connection, with a screen of its own.
fn again(s: &mut State, of: &Of) {
    if let Some(pane) = s.terminals.pane(of) {
        let face = pane.screen.as_ref().map(|screen| Screen::new(screen.size(), screen.face()));
        *pane = Pane { screen: face, focused: pane.focused, ..Pane::new(of.clone()) };
    }
    s.reread(&[STATUS]);
}

/// Keeps the terminals of the open task connected, and reads what their programs write. True when what shows changed.
pub fn follow(s: &mut State, now: i64, tx: &mut Tx) -> bool {
    follow_tools(s, now, tx);
    let open = s.open.clone();
    s.terminals.panes.retain(|p| Some(&p.of.task) == open.as_ref());
    let shown = shown(s);
    if let Some(of) = &shown
        && s.terminals.pane(of).is_none()
    {
        s.terminals.panes.push(Pane::new(of.clone()));
    }
    let ready: Vec<bool> = s.terminals.panes.iter().map(|p| status(s, &p.of).is().is_some_and(|st| st.available)).collect();
    let (wake, looked_at, covered) = (s.wake(), s.focused, s.over.is_some() || !s.top.is_empty() || s.popup.is_some());
    let mut panes = std::mem::take(&mut s.terminals.panes);
    let (mut changed, mut told, mut next) = (false, false, None::<i64>);
    for (pane, ready) in panes.iter_mut().zip(ready) {
        let shows = shown.as_ref() == Some(&pane.of);
        if pane.holds_at.is_some_and(|at| at <= now) {
            (pane.holds_at, pane.retries) = (None, 0);
        }
        let due = pane.retry_at.is_none_or(|at| at <= now);
        if let Some(screen) = pane.screen.as_mut().filter(|_| ready && due && pane.channel.is_none() && pane.conn == Conn::Connecting)
            && let Some(client) = &s.client
        {
            // What the last connection wrote is written again by this one.
            screen.reset();
            let Size { cols, rows } = screen.size();
            let door = Door { method: "terminal.open", payload: pane.of.payload(), path: "/api/terminal/", search: format!("?cols={cols}&rows={rows}") };
            pane.channel = Some(client.channel(&pane.of.task.host, door, wake.clone()));
            (pane.retry_at, pane.sized) = (None, false);
        }
        let was = pane.conn.clone();
        let focus = hear(pane, now, tx) | (shows && !pane.was_shown && pane.conn == Conn::Open);
        if focus && shows && !covered {
            tx.focus_when_shown(SCREEN, false);
        }
        pane.was_shown = shows;
        told |= was != pane.conn;
        let (cursor, turns) = pane.cursor(looked_at && shows, now);
        if let Some(screen) = pane.screen.as_mut().filter(|_| shows) {
            changed |= screen.redraw(cursor);
        }
        next = [next, turns.filter(|_| shows), pane.retry_at, pane.holds_at].into_iter().flatten().min();
    }
    s.terminals.panes = panes;
    if told {
        s.reread(&[STATUS]);
    }
    if let Some(next) = next {
        tx.wake_after(Duration::from_millis((next - now).max(1).unsigned_abs()));
    }
    changed | told
}

/// Takes what a terminal's connection brought. True when its program is there to type to.
fn hear(pane: &mut Pane, now: i64, tx: &mut Tx) -> bool {
    let (mut ready, mut read) = (false, 0);
    while let Some(heard) = pane.channel.as_ref().and_then(Channel::take) {
        match heard {
            Heard::Open => {
                pane.holds_at = Some(now + HOLDS);
                pane.say_size();
            }
            Heard::Text(said) => match serde_json::from_str::<Value>(&said).unwrap_or_default()["type"].as_str() {
                Some("ready") => {
                    (pane.conn, pane.blink_from, ready) = (Conn::Open, now, true);
                }
                Some("ping") => pane.say(&json!({ "type": "pong" })),
                _ => {}
            },
            Heard::Bytes(bytes) => {
                // The size it was opened with never reaches a relayed host, and tmux takes none before it runs.
                if !std::mem::replace(&mut pane.sized, true) {
                    pane.say_size();
                }
                read += bytes.len();
                let Some(screen) = &mut pane.screen else { continue };
                let came = screen.feed(&bytes);
                if let Some(copied) = came.copied {
                    tx.copy(copied);
                }
                pane.write(came.back);
            }
            Heard::Closed { code: Some(1000), .. } => (pane.channel, pane.conn) = (None, Conn::Ended),
            Heard::Closed { code: Some(1011), why } => {
                (pane.channel, pane.conn) = (None, Conn::Lost(if why.is_empty() { LOST.to_owned() } else { why }));
            }
            Heard::Closed { why, .. } => pane.lost(&why, now),
        }
    }
    if read > 0 {
        pane.say(&json!({ "type": "ack", "bytes": read }));
    }
    ready
}

/// Tells the hosts which tools are open here, and ends those that Settings has no more.
fn follow_tools(s: &mut State, now: i64, tx: &mut Tx) {
    let gone = |of: &&Of| {
        let host = s.host(&of.task.host).filter(|h| h.connected);
        host.is_some_and(|h| !h.settings.terminal_tools.iter().any(|t| Some(&t.id) == of.tool.as_ref()))
    };
    for of in s.terminals.open.iter().filter(gone).cloned().collect::<Vec<_>>() {
        end_tool(s, &of);
    }
    if s.terminals.open.is_empty() {
        s.terminals.alive_at = None;
        return;
    }
    let at = s.terminals.alive_at.filter(|at| *at > now).unwrap_or_else(|| {
        for of in &s.terminals.open {
            if let Some(client) = &s.client {
                // Nobody waits: a host that is away is told the next time.
                drop(client.call(&of.task.host, "terminal.keepalive", of.payload()));
            }
        }
        now + ALIVE
    });
    s.terminals.alive_at = Some(at);
    tx.wake_after(Duration::from_millis((at - now).unsigned_abs()));
}

fn face() -> Face {
    let letter = rune::text::measure("0", &[], TextStyle::new(LETTERS, 400.0).mono(), None).0;
    Face { size: LETTERS, cell: (letter, (LETTERS * LINE).round()) }
}

/// The terminal's part of the window is `w` by `h` points.
fn measured(s: &mut State, of: &Of, w: f32, h: f32) {
    // A place between two layouts: a size of nothing would throw the screen's text away.
    if w < LETTERS || h < LETTERS {
        return;
    }
    let face = face();
    let size = Size { cols: (w / face.cell.0).clamp(2.0, 1000.0) as u16, rows: (h / face.cell.1).clamp(1.0, 1000.0) as u16 };
    let wake = s.wake();
    let Some(pane) = s.terminals.pane(of) else { return };
    match &mut pane.screen {
        Some(screen) if screen.size() == size => return,
        Some(screen) => {
            screen.resize(size);
            pane.say_size();
        }
        None => pane.screen = Some(Screen::new(size, face)),
    }
    wake();
}

fn focus(s: &mut State, of: &Of, focused: bool) {
    let Some(pane) = s.terminals.pane(of) else { return };
    (pane.focused, pane.blink_from) = (focused, crate::now());
    if pane.mode().contains(TermMode::FOCUS_IN_OUT) {
        pane.write(if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
    }
    s.wake()();
}

/// The terminal that has the keyboard.
fn typing(s: &State) -> Option<Of> {
    let of = shown(s)?;
    s.terminals.panes.iter().find(|p| p.of == of && p.focused && p.conn == Conn::Open).map(|_| of)
}

fn paste(s: &mut State, of: &Of, text: &str) {
    if let Some(pane) = s.terminals.pane(of) {
        let bytes = vt_input::paste(text, pane.mode());
        pane.typed(bytes);
        s.wake()();
    }
}

fn on_key(s: &mut State, of: &Of, e: &KeyEvent, tx: &mut Tx) -> bool {
    let wake = s.wake();
    let Some(pane) = s.terminals.pane(of).filter(|p| p.conn == Conn::Open) else { return false };
    let Some(screen) = &mut pane.screen else { return false };
    if e.is_command('c')
        && let Some(text) = screen.selected()
    {
        tx.copy(text);
        screen.unselect();
        wake();
        return true;
    }
    if e.is_command('v') || e.key == Key::Insert && e.mods.shift {
        let of = of.clone();
        tx.read_clipboard(move |s: &mut State, had, _| paste(s, &of, had.text()));
        return true;
    }
    if matches!(e.key, Key::PageUp | Key::PageDown) && e.mods.shift && !screen.mode().contains(TermMode::ALT_SCREEN) {
        let page = i32::from(screen.size().rows).max(2) - 1;
        screen.scroll(if e.key == Key::PageUp { page } else { -page });
        wake();
        return true;
    }
    let Some(bytes) = vt_input::key(e, tx.key_base(), screen.mode()) else { return false };
    pane.typed(bytes);
    wake();
    true
}

/// What an input method composed, for the terminal that has the keyboard.
pub fn on_ime(s: &mut State, ime: &Ime, _: &mut Tx) -> bool {
    let Some(of) = typing(s) else { return false };
    if let (Ime::Commit(said), Some(pane)) = (ime, s.terminals.pane(&of)) {
        pane.typed(said.clone().into_bytes());
        s.wake()();
    }
    true
}

fn on_drag(s: &mut State, of: &Of, d: &Drag, tx: &mut Tx) {
    let (wake, mods) = (s.wake(), tx.mods());
    let button = match tx.button() {
        PointerButton::Middle => Button::Middle,
        PointerButton::Secondary => Button::Right,
        _ => Button::Left,
    };
    let Some(pane) = s.terminals.pane(of) else { return };
    let mode = pane.mode();
    let Some(screen) = &mut pane.screen else { return };
    let (w, h) = screen.face().cell;
    let place = |x: f32, y: f32| {
        let Size { cols, rows } = screen.size();
        ((x / w).clamp(0.0, f32::from(cols - 1)) as u16, (y / h).clamp(0.0, f32::from(rows - 1)) as u16)
    };
    let here = place(d.x, d.y);
    match d.phase {
        Phase::Down => {
            tx.focus(SCREEN, false);
            pane.last = Some(here);
            // Shift selects even when the program has the mouse.
            pane.pressed = (mode.intersects(TermMode::MOUSE_MODE) && !mods.shift).then_some(button);
            if pane.pressed.is_some() {
                pane.write(vt_input::mouse(button, Does::Press, here, mods, mode).unwrap_or_default());
            } else {
                match button {
                    Button::Left => (pane.selects, _) = (true, screen.select(screen.at(d.x, d.y), d.clicks)),
                    Button::Right if screen.selected().is_none() => screen.select(screen.at(d.x, d.y), 2),
                    _ => {}
                }
            }
        }
        Phase::Move => match pane.pressed {
            Some(held) if pane.last != Some(here) => {
                pane.last = Some(here);
                pane.write(vt_input::mouse(held, Does::Move, here, mods, mode).unwrap_or_default());
            }
            None if pane.selects => screen.select_to(screen.at(d.x, d.y)),
            _ => {}
        },
        Phase::Up => {
            let moved = here != place(d.start_x, d.start_y);
            let link = screen.link(d.x, d.y).filter(|_| button == Button::Left && !moved && d.clicks < 2 && !d.cancelled);
            let selected = std::mem::take(&mut pane.selects).then(|| screen.selected()).flatten();
            if let Some(held) = pane.pressed.take() {
                pane.write(vt_input::mouse(held, Does::Release, here, mods, mode).unwrap_or_default());
            } else if button == Button::Middle {
                let of = of.clone();
                tx.read_primary_selection(move |s: &mut State, had, _| paste(s, &of, &had.unwrap_or_default()));
            }
            if let Some(text) = selected {
                tx.offer_primary_selection(move |_: &State| text.clone());
            }
            if let Some(url) = link
                && let Err(why) = tx.open_url(&url)
            {
                s.say(format!("Couldn't open {url}: {why}"));
            }
        }
    }
    wake();
}

fn on_move(s: &mut State, of: &Of, e: PointerEvent, tx: &mut Tx) {
    let (wake, mods) = (s.wake(), tx.mods());
    let Some(pane) = s.terminals.pane(of).filter(|_| !e.pressing) else { return };
    let mode = pane.mode();
    let Some(screen) = &mut pane.screen else { return };
    let (w, h) = screen.face().cell;
    let here = ((e.x / w).max(0.0) as u16, (e.y / h).max(0.0) as u16);
    let marked = screen.point_at(Some((e.x, e.y)));
    if pane.last != Some(here) {
        pane.last = Some(here);
        pane.write(vt_input::mouse(Button::None, Does::Move, here, mods, mode).unwrap_or_default());
    }
    if marked {
        wake();
    }
}

fn on_wheel(s: &mut State, of: &Of, e: WheelEvent) -> bool {
    let wake = s.wake();
    let Some(pane) = s.terminals.pane(of).filter(|p| p.conn == Conn::Open) else { return false };
    let mode = pane.mode();
    let Some(screen) = &mut pane.screen else { return false };
    let (w, h) = screen.face().cell;
    let steps = e.ticks.unwrap_or_else(|| e.unrouted_dy.unwrap_or(e.dy) / (h * STEP));
    // The program is told of whole steps, and what scrolls here moves by rows.
    let has_mouse = mode.intersects(TermMode::MOUSE_MODE) && !e.mods.shift;
    let turned = pane.wheel + if has_mouse { steps } else { steps * STEP };
    let whole = turned.trunc();
    pane.wheel = turned - whole;
    let (n, up) = (whole.abs() as usize, whole > 0.0);
    if has_mouse {
        let here = ((e.x / w).max(0.0) as u16, (e.y / h).max(0.0) as u16);
        let one = vt_input::mouse(if up { Button::WheelUp } else { Button::WheelDown }, Does::Press, here, e.mods, mode);
        pane.write(one.unwrap_or_default().repeat(n));
    } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
        let key = KeyEvent { key: if up { Key::Up } else { Key::Down }, mods: rune::Mods::NONE };
        pane.write(vt_input::key(&key, None, mode).unwrap_or_default().repeat(n));
    } else {
        screen.scroll(whole as i32);
        wake();
    }
    true
}

/// The terminal's rows, and what they do with the keyboard and the mouse.
fn screen(pane: &Pane) -> Option<El> {
    let screen = pane.screen.as_ref()?;
    let (w, h) = screen.face().cell;
    let grid = rune::grid(screen.size().cols, w, h, screen.rows()).label("Terminal").key(SCREEN).focusable(true).no_focus_ring();
    let grid = if screen.on_link() { grid.cursor(Cursor::Pointer) } else { grid.cursor(Cursor::Text) };
    let grid = match screen.cursor() {
        Some((col, row)) if pane.focused => grid.grid_caret(col, row).ime_cursor().ime_purpose(ImePurpose::Terminal).ime_option_as_alt(true),
        Some((col, row)) => grid.grid_caret(col, row),
        None => grid,
    };
    let of = || pane.of.clone();
    let (keys, drags, moves, leaves, wheels, focuses) = (of(), of(), of(), of(), of(), of());
    let grid = grid
        .on_key(move |s: &mut State, e, tx| on_key(s, &keys, e, tx))
        .on_focus_change(move |s: &mut State, on, _| focus(s, &focuses, on))
        .pointer_buttons([PointerButton::Middle, PointerButton::Secondary])
        .on_drag(move |s: &mut State, d, tx| on_drag(s, &drags, d, tx))
        .on_pointer_move_local(move |s: &mut State, e, tx| on_move(s, &moves, e, tx))
        .on_hover_change(move |s: &mut State, on, _| {
            if !on && s.terminals.pane(&leaves).and_then(|p| p.screen.as_mut()).is_some_and(|screen| screen.point_at(None)) {
                s.wake()();
            }
        })
        .on_wheel(move |s: &mut State, e, _| on_wheel(s, &wheels, e));
    Some(grid)
}

/// The Terminal tab, or a tool's, in `width` points.
pub fn tab(s: &State, t: &TaskRef, _: &Task, tool: Option<&str>, width: f32) -> El {
    let of = Of { task: t.clone(), tool: tool.map(str::to_owned) };
    let info = tool.and_then(|id| tools(s, t).iter().find(|x| x.id == id));
    let got = status(s, &of);
    let reason = match &got {
        Got::Refused(why) => Some(why.clone()),
        Got::Is(st) if !st.available => Some(st.reason.clone().unwrap_or_else(|| "unknown reason".into())),
        _ => None,
    };
    if let Some(why) = reason {
        return col().w_full().h_full().padding(20.0).child(ui::prose(format!("Terminal unavailable: {why}")));
    }
    let pane = s.terminals.panes.iter().find(|p| p.of == of);
    let conn = pane.map_or(&Conn::Connecting, |p| &p.conn);
    let measure = of.clone();
    let place = row().key("terminal/place").w_full().grow(1.0).min_h(0.0).clip_rounded(0.0);
    let place = place.on_layout(move |s: &mut State, [_, _, w, h]| measured(s, &measure, w, h)).children(pane.and_then(screen));
    let body = col().key("terminal/body").w_full().grow(1.0).min_h(0.0).pl(12.0).pr(4.0).py(8.0).fill(rune::Color::srgb(vt::BACK)).child(place);
    let over = match conn {
        Conn::Ended => Some(info.map_or_else(|| "Session ended.".to_owned(), |x| format!("{} exited.", x.name))),
        Conn::Lost(why) => Some(format!("Terminal disconnected: {why}")),
        _ => None,
    };
    let cwd = got.is().and_then(|st| st.cwd.clone());
    let body = body.children(over.map(|said| stopped(&of, info, *conn == Conn::Ended, &said)));
    col().w_full().h_full().child(bar(&of, info, cwd, conn, width)).child(ui::line()).child(body)
}

/// What stands over a terminal that isn't connected any more.
fn stopped(of: &Of, tool: Option<&TerminalTool>, ended: bool, said: &str) -> El {
    let title = match tool {
        _ if !ended => "Reconnect".to_owned(),
        Some(tool) => format!("Start {} again", tool.name),
        None => "Start a new session".into(),
    };
    let (start, close) = (of.clone(), of.clone());
    let go = ui::button("terminal/again", &title, Kind::Primary, Look::default()).on_press(move |s: &mut State| again(s, &start));
    let close = (ended && tool.is_some())
        .then(|| ui::button("terminal/again-close", "Close", Kind::Ghost, Look::default()).on_press(move |s: &mut State| end_tool(s, &close)));
    let ink = theme::look();
    theme::set(theme::Look { dark: true, ..ink });
    let card = col()
        .role("status")
        .items_center()
        .gap(12.0)
        .max_w(440.0)
        .padding(20.0)
        .radius(10.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .child(text(said.to_owned()).font(type_::BODY).color(theme::fg()).wrap().selectable(true))
        .child(row().gap(8.0).child(go).children(close));
    theme::set(ink);
    col().key("terminal/over").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().fill(rune::Color::srgb(vt::BACK).alpha(0.7)).child(card)
}

fn bar(of: &Of, tool: Option<&TerminalTool>, cwd: Option<String>, conn: &Conn, width: f32) -> El {
    let small = |key: &str, title: &str, glyph, off: bool, help: String| {
        ui::button(key, title, Kind::Ghost, Look { icon: Some(glyph), disabled: off, ..Look::default() }).h(24.0).px(8.0).help(help)
    };
    let (anew, end) = (of.clone(), of.clone());
    let help = tool.map_or_else(|| "End the session and start a new shell".to_owned(), |t| format!("End {} and start it again", t.name));
    let restart = small("terminal/restart", "Restart", &icons::ROTATE_CCW, false, help).on_press(move |s: &mut State| {
        let of = anew.clone();
        kill(s, &anew, move |s| again(s, &of));
    });
    let stop = match tool {
        Some(tool) => {
            small("terminal/close", "Close", &icons::X, false, format!("End {} and close it", tool.name)).on_press(move |s: &mut State| end_tool(s, &end))
        }
        None => small("terminal/end", "End", &icons::SQUARE, *conn != Conn::Open, "End the tmux session".into())
            .on_press(move |s: &mut State| kill(s, &end, |_| {})),
    };
    let mono = TextStyle::new(11.5, 400.0).mono();
    let command = tool.map(|t| text(t.command.clone()).font(mono).color(theme::fg()).max_w(width * 0.35).truncate().help(t.command.clone()));
    let place = cwd.map(|cwd| {
        let said = if tool.is_some() { format!("in {cwd}") } else { cwd.clone() };
        text(said).font(mono).color(theme::muted()).shrink().truncate().help(cwd)
    });
    let state = match conn {
        Conn::Connecting => {
            Some(row().items_center().gap(5.0).child(ui::spinner(12.0, theme::faint())).child(text("Connecting…").font(type_::FAINT).color(theme::faint())))
        }
        Conn::Open => Some(row().child(text("tmux").font(type_::FAINT).color(theme::faint()))),
        _ => None,
    };
    row()
        .key("terminal/bar")
        .w_full()
        .h(34.0)
        .items_center()
        .gap(8.0)
        .pl(14.0)
        .pr(8.0)
        .child(ui::icon(&icons::SQUARE_TERMINAL, 13.0, theme::muted()))
        .children(command)
        .children(place)
        .child(spacer())
        .children(state)
        .child(restart)
        .child(stop)
}

/// The tools a task's host has, beside its tabs.
pub fn buttons(s: &State, t: &TaskRef, tab: &Tab) -> Option<El> {
    let tools = tools(s, t);
    let one = |tool: &TerminalTool| {
        let (on, open) = (*tab == Tab::Tool(tool.id.clone()), is_open(s, t, &tool.id));
        let help = if open { format!("{} (open)", tool.command) } else { format!("Open {} in a terminal", tool.command) };
        let (who, id) = (t.clone(), tool.id.clone());
        let ink = if on { theme::fg() } else { theme::muted() };
        ui::tap(format!("tool/{}", tool.id), tool.name.clone())
            .a11y_selected(on)
            .h(24.0)
            .px(9.0)
            .gap(6.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { rune::Color::TRANSPARENT })
            .hover(theme::hover())
            .help(help)
            .children(open.then(|| ui::dot(6.0, theme::green())))
            .child(text(tool.name.clone()).font(TextStyle::new(12.0, 400.0).mono()).color(ink))
            .on_press(move |s: &mut State| open_tool(s, &who, &id))
    };
    let line = || el().w(1.0).h(16.0).fill(theme::line());
    (!tools.is_empty()).then(|| row().key("task/tools").items_center().gap(2.0).child(line()).children(tools.iter().map(one)))
}
