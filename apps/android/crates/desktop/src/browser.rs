//! The task's own browser beside its thread. It runs on the task's host, for its agent as much as for people: its picture
//! is streamed here, and the mouse and the keys back (apps/web/src/components/task/BrowserStream.tsx, BrowserBar.tsx).

use std::time::Duration;

use huntaway_client::logic::links::browser_url;
use huntaway_client::{Channel, Door, Heard, Said};
use rune::tok::TextStyle;
use rune::{
    Cursor, Drag, El, Ime, ImePurpose, Key, KeyEvent, Mods, Phase, PhysicalKeyCode, PointerButton, PointerEvent, TextEdit, Tx, WheelEvent, col, el, row, text,
};
use serde_json::{Value, json};

use crate::film::{self, Film};
use crate::state::{State, TaskRef};
use crate::task::Aside;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, terminal};

pub const PAGE: &str = "browser/page";
pub const ADDRESS: &str = "browser/address";
const LOST: &str = "The browser's connection closed: trying again…";
const HALF: f32 = 0.5;
/// So many tasks' pages are remembered.
const PAGES: usize = 200;
/// A window that is being resized tells the page its size this long after it stops.
const RESTS: i64 = 150;

#[derive(Clone, Debug, PartialEq)]
enum Conn {
    Connecting,
    Open,
    /// The host fetches its browser, the first time one is wanted.
    Installing {
        phase: String,
        received: f64,
        total: f64,
    },
    /// It is a pane of the desktop app on its host, and isn't streamed.
    Elsewhere,
    /// It is tried again.
    Lost(String),
    Failed(String),
}

struct Pane {
    task: TaskRef,
    conn: Conn,
    channel: Option<Channel>,
    retries: u32,
    retry_at: Option<i64>,
    /// The page to open first.
    start: String,
    url: String,
    title: String,
    loading: bool,
    failure: Option<String>,
    film: Film,
    /// How large the page is, in its own measure.
    page: (f32, f32),
    /// Its room here, once it was laid out, and what the host was told of it.
    room: Option<(f32, f32)>,
    told: Option<(u32, u32)>,
    resize_at: Option<i64>,
    focused: bool,
    /// A button is held on it, which then says where the pointer is.
    held: bool,
}

#[derive(Default)]
pub struct Ui {
    pane: Option<Pane>,
    pub address: TextEdit,
    /// The address is being written: the page's own doesn't take its place.
    writes: bool,
    bad: bool,
    /// The browser's part of the width while the line between is dragged.
    drags: Option<f32>,
}

fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// `modifiers` of a page's events.
fn bits(mods: Mods) -> u8 {
    let ctrl = mods.ctrl || cfg!(not(target_os = "macos")) && mods.cmd;
    let meta = mods.logo || cfg!(target_os = "macos") && mods.cmd;
    u8::from(mods.alt) | u8::from(ctrl) << 1 | u8::from(meta) << 2 | u8::from(mods.shift) << 3
}

/// The number that pages know a key by (`KeyboardEvent.keyCode`).
fn number(key: &Key, code: &str) -> u32 {
    let of = |c: char| u32::from(c.to_ascii_uppercase());
    if let Some(c) = code.strip_prefix("Key").or_else(|| code.strip_prefix("Digit")).and_then(|c| c.chars().next()) {
        return of(c);
    }
    match key {
        Key::Backspace => 8,
        Key::Tab => 9,
        Key::Enter => 13,
        Key::Escape => 27,
        Key::PageUp => 33,
        Key::PageDown => 34,
        Key::End => 35,
        Key::Home => 36,
        Key::Left => 37,
        Key::Up => 38,
        Key::Right => 39,
        Key::Down => 40,
        Key::Insert => 45,
        Key::Delete => 46,
        Key::Function(n) => 111 + u32::from(*n),
        Key::Text(said) => match said.chars().next() {
            Some(c) if c.is_ascii_alphanumeric() || c == ' ' => of(c),
            Some(c) => match c {
                ';' | ':' => 186,
                '=' | '+' => 187,
                ',' | '<' => 188,
                '-' | '_' => 189,
                '.' | '>' => 190,
                '/' | '?' => 191,
                '`' | '~' => 192,
                '[' | '{' => 219,
                '\\' | '|' => 220,
                ']' | '}' => 221,
                '\'' | '"' => 222,
                _ => 0,
            },
            None => 0,
        },
        Key::Command(c) => of(*c),
        _ => 0,
    }
}

/// A key as the page hears it.
fn key(e: &KeyEvent, code: Option<PhysicalKeyCode>, down: bool) -> Option<Value> {
    let name = rune::dom_key(&e.key)?;
    let code = code.and_then(rune::dom_code).unwrap_or_default();
    let mods = bits(e.mods);
    let mut said = json!({
        "type": "key", "action": if down { "down" } else { "up" }, "key": name, "code": code, "keyCode": number(&e.key, code), "modifiers": mods,
    });
    let types = match &e.key {
        Key::Text(typed) if mods & 7 == 0 => Some(typed.as_str()),
        Key::Enter => Some("\r"),
        _ => None,
    };
    if let Some(types) = types.filter(|_| down) {
        said["text"] = types.into();
    }
    Some(said)
}

impl Pane {
    fn new(task: TaskRef, start: String) -> Self {
        Self {
            task,
            conn: Conn::Connecting,
            channel: None,
            retries: 0,
            retry_at: None,
            start,
            url: String::new(),
            title: String::new(),
            loading: false,
            failure: None,
            film: Film::default(),
            page: (0.0, 0.0),
            room: None,
            told: None,
            resize_at: None,
            focused: false,
            held: false,
        }
    }

    fn say(&self, what: &Value) {
        if let Some(channel) = &self.channel {
            channel.say(Said::Text(what.to_string()));
        }
    }

    /// The size to ask for: a page has a least one.
    fn size(&self) -> Option<(u32, u32)> {
        self.room.map(|(w, h)| (w.round().max(200.0) as u32, h.round().max(150.0) as u32))
    }

    /// What a point of its room is on the page.
    fn point(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let (shown, room) = (self.film.size()?, self.room?);
        let at = film::place(shown, room, (x, y)).filter(|_| self.page.0 > 0.0)?;
        Some((at.0 * self.page.0 / shown.0, at.1 * self.page.1 / shown.1))
    }

    fn lost(&mut self, why: String, now: i64) {
        self.channel = None;
        if !matches!(self.conn, Conn::Elsewhere | Conn::Failed(_)) {
            self.retries += 1;
            self.retry_at = Some(now + (500_i64 << self.retries.min(10)).min(10_000));
            self.conn = Conn::Lost(why);
        }
    }

    fn hear(&mut self, said: &Value) {
        let text = |key: &str| said[key].as_str().unwrap_or_default().to_owned();
        let number = |key: &str| said[key].as_f64().unwrap_or_default();
        match said["type"].as_str() {
            Some("page") => {
                (self.url, self.title, self.loading) = (text("url"), text("title"), said["loading"] == true);
                if self.url == "about:blank" {
                    self.url.clear();
                }
            }
            Some("viewport") => {
                self.page = (number("width") as f32, number("height") as f32);
                (self.conn, self.retries) = (Conn::Open, 0);
            }
            Some("installing") => self.conn = Conn::Installing { phase: text("phase"), received: number("received"), total: number("total") },
            Some("desktop") => self.conn = Conn::Elsewhere,
            Some("error") if self.conn == Conn::Open => self.failure = Some(text("message")),
            Some("error") => self.conn = Conn::Failed(text("message")),
            _ => {}
        }
    }
}

/// The page that a task's browser was last at, or its preview.
fn start_of(s: &State, t: &TaskRef) -> String {
    let key = format!("{}:{}", t.host, t.id);
    let last = s.prefs.browsed.iter().find(|(of, _)| *of == key).map(|(_, url)| url.clone());
    last.or_else(|| s.task(t)?.preview_url.clone()).unwrap_or_default()
}

fn remember(s: &mut State, t: &TaskRef, url: &str) {
    let key = format!("{}:{}", t.host, t.id);
    if s.prefs.browsed.iter().any(|(of, had)| *of == key && had == url) {
        return;
    }
    s.prefer(|p| {
        p.browsed.retain(|(of, _)| *of != key);
        p.browsed.push((key, url.to_owned()));
        let over = p.browsed.len().saturating_sub(PAGES);
        p.browsed.drain(..over);
    });
}

/// Opens the open task's browser, or closes it.
pub fn toggle(s: &mut State, tx: &mut Tx) {
    if s.task.aside == Some(Aside::Browser) {
        s.task.aside = None;
    } else {
        (s.task.aside, s.beside) = (Some(Aside::Browser), false);
        tx.focus_when_shown(ADDRESS, false);
    }
}

/// Keeps the browser that is shown connected. True when what shows changed.
pub fn follow(s: &mut State, now: i64, tx: &mut Tx) -> bool {
    let wanted = s.open.clone().filter(|_| s.task.aside == Some(Aside::Browser));
    if s.browser.pane.as_ref().map(|p| &p.task) != wanted.as_ref() {
        s.browser = Ui::default();
        if let Some(t) = wanted {
            let start = start_of(s, &t);
            s.browser.pane = Some(Pane::new(t, start));
        }
    }
    let wake = s.wake();
    let Some(pane) = &mut s.browser.pane else { return false };
    let (was, had) = (pane.conn.clone(), pane.url.clone());
    let stopped = matches!(pane.conn, Conn::Elsewhere | Conn::Failed(_));
    if let Some((width, height)) = pane.size().filter(|_| pane.channel.is_none() && !stopped && pane.retry_at.is_none_or(|at| at <= now))
        && let Some(client) = &s.client
    {
        let mut payload = json!({ "task_id": pane.task.id, "width": width, "height": height });
        let mut search = format!("?width={width}&height={height}");
        if !pane.start.is_empty() {
            payload["url"] = pane.start.as_str().into();
            search += &format!("&url={}", huntaway_client::logic::connect::encoded(&pane.start));
        }
        let door = Door { method: "browser.open", payload, path: "/api/browser/", search };
        pane.channel = Some(client.channel(&pane.task.host, door, wake.clone()));
        (pane.retry_at, pane.told) = (None, Some((width, height)));
        if pane.film.size().is_none() {
            pane.conn = Conn::Connecting;
        }
    }
    let mut changed = false;
    while let Some(heard) = pane.channel.as_ref().and_then(Channel::take) {
        changed = true;
        match heard {
            Heard::Open => {}
            Heard::Text(said) => pane.hear(&serde_json::from_str(&said).unwrap_or_default()),
            Heard::Bytes(bytes) => pane.film.put(bytes, wake.clone()),
            Heard::Closed { why, .. } => {
                let why = if pane.conn == Conn::Connecting && !why.is_empty() { why } else { LOST.to_owned() };
                pane.lost(why, now);
            }
        }
    }
    let turned = pane.film.turn();
    // The next picture is sent once this one is taken.
    for _ in 0..turned.done {
        pane.say(&json!({ "type": "ack" }));
    }
    if pane.resize_at.is_some_and(|at| at <= now) {
        pane.resize_at = None;
        if let Some((width, height)) = pane.size().filter(|size| pane.told != Some(*size)) {
            pane.told = Some((width, height));
            pane.say(&json!({ "type": "resize", "width": width, "height": height }));
        }
    }
    if let Some(next) = [pane.retry_at, pane.resize_at].into_iter().flatten().min() {
        tx.wake_after(Duration::from_millis((next - now).max(1).unsigned_abs()));
    }
    let (t, url, turned_to) = (pane.task.clone(), pane.url.clone(), pane.url != had);
    changed |= turned.changed | (was != pane.conn);
    if turned_to {
        if !s.browser.writes {
            s.browser.address = TextEdit::new(&url);
        }
        if is_web(&url) {
            if let Some(pane) = &mut s.browser.pane {
                pane.start.clone_from(&url);
            }
            remember(s, &t, &url);
        }
    }
    changed
}

fn measured(s: &mut State, w: f32, h: f32) {
    let wake = s.wake();
    let Some(pane) = s.browser.pane.as_mut().filter(|_| w > 1.0 && h > 1.0) else { return };
    if pane.room.replace((w, h)) != Some((w, h)) {
        pane.resize_at = pane.told.map(|_| crate::now() + RESTS);
        wake();
    }
}

fn say(s: &State, what: &Value) {
    if let Some(pane) = &s.browser.pane {
        pane.say(what);
    }
}

fn go(s: &mut State, tx: &mut Tx) {
    let Some(url) = browser_url(&s.browser.address.text) else {
        s.browser.bad = true;
        return;
    };
    (s.browser.writes, s.browser.bad) = (false, false);
    if let Some(pane) = &mut s.browser.pane {
        pane.failure = None;
        if pane.channel.is_none() || pane.conn != Conn::Open {
            // It is where the browser starts, once it is there.
            pane.start.clone_from(&url);
        }
    }
    say(s, &json!({ "type": "navigate", "url": url }));
    tx.focus(PAGE, false);
}

/// Puts the page's own address back.
fn unwrite(s: &mut State, tx: &mut Tx) {
    let url = s.browser.pane.as_ref().map(|p| p.url.clone()).unwrap_or_default();
    (s.browser.address, s.browser.writes, s.browser.bad) = (TextEdit::new(&url), false, false);
    tx.blur();
}

fn on_key(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> bool {
    if e.is_command('v') {
        tx.read_clipboard(|s: &mut State, had, _| {
            if !had.text().is_empty() {
                say(s, &json!({ "type": "text", "text": had.text() }));
            }
        });
        return true;
    }
    let Some(said) = key(e, tx.physical_key(), true) else { return false };
    say(s, &said);
    true
}

/// What an input method composed, for the page that has the keyboard.
pub fn on_ime(s: &mut State, ime: &Ime, tx: &mut Tx) -> bool {
    if !s.browser.pane.as_ref().is_some_and(|p| p.focused) {
        return terminal::on_ime(s, ime, tx);
    }
    if let Ime::Commit(said) = ime {
        say(s, &json!({ "type": "text", "text": said }));
    }
    true
}

fn on_drag(s: &mut State, d: &Drag, tx: &mut Tx) {
    let (button, held) = match tx.button() {
        PointerButton::Secondary => ("right", 2),
        PointerButton::Middle => ("middle", 4),
        _ => ("left", 1),
    };
    if d.phase == Phase::Down {
        tx.focus(PAGE, false);
    }
    let Some(pane) = &mut s.browser.pane else { return };
    pane.held = d.phase != Phase::Up;
    let (w, h) = pane.room.unwrap_or((d.w, d.h));
    // One that is let go of beside the page is let go of all the same.
    let Some((x, y)) = pane.point(d.x, d.y).or_else(|| (d.phase == Phase::Up).then(|| pane.point(w / 2.0, h / 2.0)).flatten()) else { return };
    let (action, button, buttons, clicks) = match d.phase {
        Phase::Down => ("down", button, held, d.clicks.max(1)),
        Phase::Move => ("move", "none", held, 0),
        Phase::Up => ("up", button, 0, d.clicks.max(1)),
    };
    pane.say(&json!({
        "type": "mouse", "action": action, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": clicks, "modifiers": bits(tx.mods()),
    }));
}

fn on_move(s: &mut State, e: PointerEvent, tx: &mut Tx) {
    if let Some(pane) = s.browser.pane.as_ref().filter(|p| !e.pressing && !p.held)
        && let Some((x, y)) = pane.point(e.x, e.y)
    {
        pane.say(&json!({
            "type": "mouse", "action": "move", "x": x, "y": y, "button": "none", "buttons": 0, "clickCount": 0, "modifiers": bits(tx.mods()),
        }));
    }
}

fn on_wheel(s: &mut State, e: WheelEvent) -> bool {
    let Some(pane) = &s.browser.pane else { return false };
    let Some((x, y)) = pane.point(e.x, e.y) else { return false };
    // Here down is up: what a wheel moves is the page, not the window over it.
    pane.say(&json!({ "type": "wheel", "x": x, "y": y, "dx": -e.dx, "dy": -e.dy, "modifiers": bits(e.mods) }));
    true
}

fn bar(s: &State, pane: Option<&Pane>) -> El {
    let open = pane.is_some_and(|p| p.conn == Conn::Open);
    let loading = pane.is_some_and(|p| p.loading);
    let step = |key: &str, label: &str, glyph, go: &'static str| {
        let button = ui::icon_button(key, label, glyph, 26.0).disabled(!open).on_press(move |s: &mut State| say(s, &json!({ "type": "go", "go": go })));
        if open { button } else { button.opacity(0.45) }
    };
    let again = if loading { step("browser/reload", "Stop loading", &icons::X, "stop") } else { step("browser/reload", "Reload", &icons::ROTATE_CW, "reload") };
    let help = if s.browser.bad { "Not a web address: only http: and https: pages open here" } else { pane.map_or("", |p| p.title.as_str()) };
    let address = ui::input(ADDRESS, "Address", "Address, or a port on localhost", &s.browser.address)
        .font(TextStyle::new(12.0, 400.0).mono())
        .min_h(28.0)
        .py(5.0)
        .single_line()
        .on_edit(|s: &mut State| &mut s.browser.address)
        .on_input_change(|s: &mut State, _: &mut Tx| (s.browser.writes, s.browser.bad) = (true, false))
        .on_input_key(|s: &mut State, k: &KeyEvent, tx: &mut Tx| {
            let out = k.key == Key::Escape;
            if out {
                unwrite(s, tx);
            }
            out
        })
        .on_focus_change(|s: &mut State, on, tx| {
            if on {
                tx.select_all_text(ADDRESS);
            } else {
                s.browser.writes = false;
            }
        })
        .on_submit(go);
    let address = if s.browser.bad { address.border(1.0, theme::red()).focus_border(theme::red()) } else { address };
    let address = if help.is_empty() { address } else { address.help(help.to_owned()) };
    row()
        .key("browser/bar")
        .w_full()
        .h(38.0)
        .items_center()
        .gap(2.0)
        .px(6.0)
        .child(step("browser/back", "Back", &icons::ARROW_LEFT, "back"))
        .child(step("browser/forward", "Forward", &icons::ARROW_RIGHT, "forward"))
        .child(again)
        .child(row().grow(1.0).min_w(0.0).px(4.0).child(address))
        .child(ui::icon_button("browser/close", "Close the browser", &icons::X, 26.0).on_press(|s: &mut State| s.task.aside = None))
}

fn no_page(said: Vec<El>) -> El {
    let inner = col().max_w(340.0).items_center().gap(12.0).child(ui::icon(&icons::GLOBE, 22.0, theme::faint())).children(said);
    col().key("browser/none").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).center().padding(24.0).child(inner)
}

fn hint() -> El {
    let said = "Type an address above: a port like 5173 opens localhost on the task's host. The agent uses this browser too.";
    no_page(vec![ui::prose(said)])
}

/// What is said over the page, or in its place.
fn over(pane: &Pane) -> Vec<El> {
    let plain = |said: String| no_page(vec![ui::prose(said)]);
    let shown = pane.film.size().is_some();
    let mut all = Vec::new();
    match &pane.conn {
        Conn::Connecting if !shown => {
            if pane.start.is_empty() {
                all.push(hint());
            }
            let busy = row()
                .items_center()
                .gap(6.0)
                .child(ui::spinner(13.0, theme::muted()))
                .child(text("Opening the task's browser…").font(type_::SMALL).color(theme::muted()));
            all.push(row().key("browser/opening").pin(Some(0.0), None, Some(0.0), Some(12.0)).center().child(busy));
        }
        Conn::Open if !shown || pane.url.is_empty() && pane.start.is_empty() => all.push(hint().fill(theme::bg())),
        Conn::Installing { phase, received, total } => {
            let far =
                if phase == "downloading" && *total > 0.0 { format!(", {} of {} MB", (received / 1e6).round(), (total / 1e6).round()) } else { String::new() };
            all.push(plain(format!("The host is getting its headless browser for the first time ({phase}{far}).")));
        }
        Conn::Elsewhere => all.push(plain("This task's browser is open in the desktop app on its host, so it isn't streamed here.".into())),
        Conn::Failed(why) => {
            let again = ui::button("browser/again", "Retry", Kind::Ghost, Look::default()).on_press(|s: &mut State| {
                if let Some(pane) = s.browser.pane.take() {
                    s.browser.pane = Some(Pane { room: pane.room, ..Pane::new(pane.task, pane.start) });
                    s.wake()();
                }
            });
            all.push(no_page(vec![ui::prose(why.clone()), again]));
        }
        Conn::Lost(why) if !shown => all.push(plain(why.clone())),
        _ => {}
    }
    all.extend(pane.failure.as_ref().map(|why| {
        let said = ui::error_bar("browser/failed", why, |s| {
            if let Some(pane) = &mut s.browser.pane {
                pane.failure = None;
            }
        });
        row().key("browser/failure").pin(Some(0.0), None, Some(0.0), Some(0.0)).fill(theme::bg()).child(said)
    }));
    all
}

/// The browser, in the room it is given.
pub fn view(s: &State) -> El {
    let pane = s.browser.pane.as_ref();
    let title = pane.map(|p| p.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| "The task's browser".into());
    let page = pane.and_then(|p| p.film.view()).map(|page| {
        let page = page.key(PAGE).role("img").label(title).w_full().h_full().focusable(true).no_focus_ring().cursor(Cursor::Default);
        let page = if pane.is_some_and(|p| p.focused) { page.ime_cursor().ime_purpose(ImePurpose::Normal) } else { page };
        page.on_key(on_key)
            .on_key_up(|s: &mut State, e, tx| {
                let said = key(e, tx.physical_key(), false);
                said.map(|said| say(s, &said)).is_some()
            })
            .on_focus_change(|s: &mut State, on, _| {
                if let Some(pane) = &mut s.browser.pane {
                    pane.focused = on;
                }
            })
            .pointer_buttons([PointerButton::Middle, PointerButton::Secondary])
            .on_drag(|s: &mut State, d, tx| on_drag(s, d, tx))
            .on_pointer_move_local(on_move)
            .on_wheel(|s: &mut State, e, _| on_wheel(s, e))
    });
    let place = col().key("browser/place").w_full().grow(1.0).min_h(0.0).fill(theme::panel());
    let place = place.on_layout(|s: &mut State, [_, _, w, h]| measured(s, w, h)).children(page).children(pane.map(over).unwrap_or_default());
    col().key("browser").w_full().h_full().child(bar(s, pane)).child(ui::line()).child(place)
}

/// The browser's part of a task's width.
pub fn share(s: &State) -> f32 {
    s.browser.drags.unwrap_or_else(|| s.prefs.browser_share.map_or(HALF, |n| f32::from(n) / 100.0)).clamp(0.2, 0.8)
}

/// The line between the task and its browser, which is dragged to share `width` out.
pub fn splitter(s: &State, width: f32) -> El {
    let line = if s.browser.drags.is_some() { theme::accent() } else { theme::line() };
    row()
        .key("browser/share")
        .role("separator")
        .label("Resize the browser")
        .help("Drag to resize the browser")
        .w(5.0)
        .h_full()
        .cursor(Cursor::ResizeColumn)
        .hover(theme::accent().alpha(0.4))
        .child(el().w(1.0).h_full().fill(line))
        .on_drag(move |s: &mut State, d: &mut Drag, _| {
            let keep = |s: &mut State, share: f32| s.prefer(|p| p.browser_share = Some((share * 100.0).round() as u8));
            match d.phase {
                Phase::Down if d.clicks == 2 => keep(s, HALF),
                Phase::Down => {}
                Phase::Move => {
                    let began = s.prefs.browser_share.map_or(HALF, |n| f32::from(n) / 100.0);
                    s.browser.drags = Some((began - d.dx / width).clamp(0.2, 0.8));
                }
                Phase::Up => {
                    if let Some(share) = s.browser.drags.take() {
                        keep(s, share);
                    }
                }
            }
        })
}

/// The button that opens it, beside a task's tabs.
pub fn button(s: &State) -> El {
    let on = s.task.aside == Some(Aside::Browser);
    let label = if on { "Close the browser" } else { "The task's browser, beside the thread" };
    ui::icon_button("task/browser", label, &icons::GLOBE, 28.0)
        .a11y_selected(on)
        .fill(if on { theme::raised() } else { rune::Color::TRANSPARENT })
        .on_press(toggle)
}

/// A browser that shows `picture` of a page, with no host behind it, for the scenes.
pub fn put(s: &mut State, t: &TaskRef, conn: &str, picture: Option<Vec<u8>>) {
    let mut pane = Pane::new(t.clone(), String::new());
    for said in
        [json!({ "type": "page", "url": "http://localhost:5173/", "title": "Kererū", "loading": false }), serde_json::from_str(conn).unwrap_or_default()]
    {
        pane.hear(&said);
    }
    if let Some(picture) = picture {
        pane.start.clone_from(&pane.url);
        pane.film.put(picture, s.wake());
    } else {
        pane.url.clear();
    }
    s.browser = Ui { address: TextEdit::new(&pane.url), pane: Some(pane), ..Ui::default() };
    s.task.aside = Some(Aside::Browser);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_reach_the_page_as_a_browser_has_them() {
        let press = |of: Key, mods: Mods, code: Option<PhysicalKeyCode>| key(&KeyEvent { key: of, mods }, code, true).unwrap();
        assert_eq!(
            press(Key::Text("A".into()), Mods::SHIFT, Some(PhysicalKeyCode::KeyA)),
            json!({ "type": "key", "action": "down", "key": "A", "code": "KeyA", "keyCode": 65, "modifiers": 8, "text": "A" })
        );
        let ctrl = Mods { cmd: true, ctrl: true, ..Mods::NONE };
        assert_eq!(press(Key::Command('a'), ctrl, None), json!({ "type": "key", "action": "down", "key": "a", "code": "", "keyCode": 65, "modifiers": 2 }));
        assert_eq!(press(Key::Enter, Mods::NONE, None)["text"], "\r");
        assert_eq!(
            (press(Key::Left, Mods::NONE, None)["key"].clone(), press(Key::Function(5), Mods::NONE, None)["keyCode"].clone()),
            (json!("ArrowLeft"), json!(116))
        );
        assert!(key(&KeyEvent { key: Key::Enter, mods: Mods::NONE }, None, false).unwrap()["text"].is_null(), "a key that is let go of types nothing");
    }
}
