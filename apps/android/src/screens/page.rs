//! A plugin's page, and every way to one (apps/mobile/src/app/page.tsx, components/pluginFrame.tsx, `openTarget` in
//! state/board.ts).
//!
//! The page is untrusted HTML in a web view of Android's that lies over the place [`view`] keeps for it, above everything
//! Rune draws. [`sync`] is what keeps the two together: it loads each open page, hides the web view when its screen is
//! covered or left, and passes messages both ways. A page whose screen is still open below keeps its web view, so a
//! half-written comment is there on the way back.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};

use huntaway_client::logic::pages::{
    FrameContext, FrameMessage, FrameOptions, PageRef, Target, deliver_script, frame_base, frame_document, frame_event, frame_hosts, frame_link, frame_message,
    frame_reply, message_link, openable, page_href, page_path, query_of, target_of_board_path, target_of_path,
};
use huntaway_client::model::{Plugin, Session, Status};
use huntaway_client::{Board, CallError};
use huntaway_platform::web;
use rune::{Color, Cx, El, Tx, col, el};
use serde_json::{Value, json};

use crate::state::{Screen, Sheet, State, Tab, TaskRef};
use crate::{icons, screens, theme, ui};

/// A page on its host.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    host: String,
    page: PageRef,
}

#[derive(Debug, Default)]
enum Shown {
    #[default]
    Loading,
    Failed(String),
    Page {
        title: Option<String>,
        empty: bool,
    },
    /// Its process died.
    Stopped,
}

/// One open page and its web view, which goes with it.
#[derive(Debug)]
struct Frame {
    view: i64,
    shown: Shown,
    html: String,
    /// Goes up with every load, so an answer to the page before isn't given to the one after.
    loads: u32,
    /// Goes up with every fetch, so only the last one's answer counts.
    fetches: u32,
    /// The plugin's last word that its pages are to be read again.
    reload: u64,
    /// The last event passed on, by host.
    heard: HashMap<String, u64>,
    peers: Value,
    scrolled: f64,
    /// When it last led somewhere, on the frame clock.
    moved: f64,
    place: Option<[f32; 4]>,
}

impl Frame {
    fn new(reload: u64) -> Self {
        static NEXT: AtomicI64 = AtomicI64::new(1);
        Self {
            view: NEXT.fetch_add(1, Ordering::Relaxed),
            shown: Shown::default(),
            html: String::new(),
            loads: 0,
            fetches: 0,
            reload,
            heard: HashMap::new(),
            peers: Value::Null,
            scrolled: 0.0,
            moved: f64::MIN,
            place: None,
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        if self.loads > 0 {
            web::close(self.view);
        }
    }
}

/// A host's plugins, as `plugins.list` last told them.
#[derive(Debug, Default)]
pub enum Listed {
    #[default]
    Loading,
    Failed,
    Plugins(Vec<Plugin>),
}

#[derive(Debug, Default)]
pub struct Ui {
    frames: HashMap<Key, Frame>,
    plugins: HashMap<String, Listed>,
    live: HashMap<String, bool>,
    /// Where the web view on top is, if one is.
    placed: Option<(i64, [f32; 4])>,
    /// Where a link into the app leads, until there is a board to open it on.
    pub link: Option<Target>,
}

pub fn header(s: &State, page: &PageRef) -> El {
    let title = plugin_host(&s.board, page).and_then(|host| s.pages.frames.get(&Key { host, page: page.clone() })).and_then(|f| match &f.shown {
        Shown::Page { title, .. } => title.clone(),
        _ => None,
    });
    let web = format!("{}{}", s.link.url, page_href(page));
    rune::row().grow(1.0).shrink().items_center().child(ui::header_title(title.unwrap_or_default())).child(
        ui::icon_button("page/web", "Open on the web", icons::OPEN_OUTLINE, theme::muted())
            .on_press(move |_: &mut State, tx: &mut Tx| open_in_browser(&web, tx)),
    )
}

pub fn view(s: &State, page: &PageRef, _cx: &mut Cx<State>) -> El {
    match plugin_host(&s.board, page) {
        Some(host) => frame(s, &host, page),
        None => waiting(),
    }
}

fn waiting() -> El {
    col().w_full().grow(1.0).items_center().pt(32.0).fill(theme::bg()).child(ui::spinner(24.0, theme::accent()))
}

/// The place a page is shown in, or what there is to say instead.
pub fn frame(s: &State, host: &str, page: &PageRef) -> El {
    let key = Key { host: host.to_owned(), page: page.clone() };
    let Some(frame) = s.pages.frames.get(&key) else { return waiting() };
    match &frame.shown {
        Shown::Loading => waiting(),
        Shown::Failed(why) => ui::empty("This page can't be shown.", Some(why), Some(icons::ALERT_CIRCLE_OUTLINE)),
        Shown::Page { empty: true, .. } => el().grow(1.0),
        Shown::Page { .. } if !web::available() => {
            let url = format!("{}{}", s.link.url, page_href(page));
            let open = ui::button("page/open", "Open in the browser", ui::Kind::Secondary, ui::Look { icon: Some(icons::OPEN_OUTLINE), ..Default::default() });
            col()
                .w_full()
                .items_center()
                .child(ui::empty("This page is on the web.", Some("Only a phone shows a plugin's pages in the app."), Some(icons::BROWSERS_OUTLINE)))
                .child(open.on_press(move |_: &mut State, tx: &mut Tx| open_in_browser(&url, tx)))
        }
        Shown::Page { title, .. } => el()
            .key(format!("page/frame/{}", frame.view))
            .label(title.as_ref().unwrap_or(&page.plugin).clone())
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .fill(theme::bg())
            .on_layout_tx(move |s: &mut State, rect, _| {
                if let Some(frame) = s.pages.frames.get_mut(&key) {
                    frame.place = Some(rect);
                }
                place(s);
            }),
        Shown::Stopped => {
            let again = ui::button("page/again", "Load it again", ui::Kind::Secondary, ui::Look { icon: Some(icons::REFRESH), ..Default::default() });
            col()
                .w_full()
                .items_center()
                .child(ui::empty("This page stopped.", Some("Android ended it, as it does with a page that uses too much."), Some(icons::ALERT_CIRCLE_OUTLINE)))
                .child(again.on_press(move |s: &mut State| {
                    if let Some(frame) = s.pages.frames.get_mut(&key) {
                        frame.html.clear();
                    }
                    fetch(s, &key);
                }))
        }
    }
}

/// What a host's plugins are, once [`sync`] has asked.
pub fn plugins<'a>(s: &'a State, host: &str) -> &'a Listed {
    s.pages.plugins.get(host).unwrap_or(&Listed::Loading)
}

/// Has `host` run `plugins`, for a scene or a test.
pub fn set_plugins(s: &mut State, host: &str, plugins: Vec<Plugin>) {
    s.pages.plugins.insert(host.to_owned(), Listed::Plugins(plugins));
}

/// `pluginHost` in packages/client/src/logic.ts: the host of the profile a path starts with, else the hub's own.
fn plugin_host(b: &Board, page: &PageRef) -> Option<String> {
    let path = page_path(&page.path);
    let first = path.split('/').next().filter(|p| !p.is_empty());
    if let Some(first) = first {
        let of = |p: &&huntaway_client::model::Profile| p.id == first;
        let local = b.profiles.iter().filter(of).find(|p| Some(&p.host_id) == b.local_host_id.as_ref());
        match local.or_else(|| b.profiles.iter().find(of)) {
            Some(at) => return Some(at.host_id.clone()),
            None if !b.loaded => return None,
            None => {}
        }
    }
    b.local_host_id.clone()
}

/// The page on top, when nothing of the app's is over it.
fn on_top(s: &State) -> Option<Key> {
    if s.sheet.is_some() {
        return None;
    }
    match s.stack.last() {
        Some(Screen::Page(page)) => Some(Key { host: plugin_host(&s.board, page)?, page: page.clone() }),
        Some(_) => None,
        None if s.tab == Tab::Docs => docs_page(s),
        None => None,
    }
}

fn docs_page(s: &State) -> Option<Key> {
    screens::docs::shown(s).map(|(host, page)| Key { host, page })
}

/// Brings the open pages up to date with the board and what they said. True when something shown changed.
pub fn sync(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    for told in web::told() {
        changed |= hear(s, told, tx);
    }
    if s.client.is_some() {
        if s.board.loaded
            && let Some(target) = s.pages.link.take()
        {
            open_target(s, target, false, None, tx);
            changed = true;
        }
        lives(s);
        opened(s);
        pass_on(s);
    }
    place(s);
    changed
}

/// Takes what the web views say. True when something shown changed.
fn hear(s: &mut State, told: web::Told, tx: &mut Tx) -> bool {
    match told {
        web::Told::Message(view, text) => {
            said(s, view, &text, tx);
            false
        }
        web::Told::Gone(view) => {
            let Some(frame) = s.pages.frames.values_mut().find(|f| f.view == view) else { return false };
            frame.shown = Shown::Stopped;
            // Its web view went too: the same page again is to be loaded, and not taken to be there still.
            frame.html.clear();
            true
        }
        web::Told::Reset => {
            s.pages.placed = None;
            for (key, frame) in &mut s.pages.frames {
                if frame.loads > 0 && !frame.html.is_empty() {
                    load(key, frame);
                }
            }
            false
        }
    }
}

/// Asks a host that is back for its plugins, which it may have started again with others, and for the pages that failed.
fn lives(s: &mut State) {
    let mut back = Vec::new();
    for (host, session) in &s.board.sessions {
        let live = *session == Session::Live;
        if s.pages.live.insert(host.clone(), live) == Some(false) && live {
            back.push(host.clone());
        }
    }
    if back.is_empty() {
        return;
    }
    for host in back.iter().filter(|host| s.pages.plugins.contains_key(*host)).cloned().collect::<Vec<_>>() {
        ask(s, &host);
    }
    let failed: Vec<Key> =
        s.pages.frames.iter().filter(|(k, f)| matches!(f.shown, Shown::Failed(_)) && back.contains(&k.host)).map(|(k, _)| k.clone()).collect();
    for key in failed {
        fetch(s, &key);
    }
}

/// Fetches pages newly open or to be read again, and lets go of those closed.
fn opened(s: &mut State) {
    let listed = match s.tab {
        Tab::Docs => screens::docs::home(s).map(|(host, _)| host),
        Tab::Board => s.board.local_host_id.clone(),
        _ => None,
    };
    if let Some(host) = listed {
        list(s, &host);
    }
    let docs = docs_page(s).filter(|key| s.tab == Tab::Docs || s.pages.frames.contains_key(key));
    let wanted: Vec<Key> = s
        .stack
        .iter()
        .filter_map(|screen| if let Screen::Page(page) = screen { Some(page) } else { None })
        .filter_map(|page| Some(Key { host: plugin_host(&s.board, page)?, page: page.clone() }))
        .chain(docs)
        .collect();
    s.pages.frames.retain(|key, _| wanted.contains(key));
    for key in wanted {
        let Some(client) = &s.client else { return };
        let reload = client.plugin_events(&key.host, &key.page.plugin).reload;
        match s.pages.frames.get_mut(&key) {
            Some(frame) if frame.reload == reload => {}
            Some(frame) => {
                frame.reload = reload;
                fetch(s, &key);
            }
            None => {
                s.pages.frames.insert(key.clone(), Frame::new(reload));
                fetch(s, &key);
            }
        }
    }
}

/// Asks for a host's plugins, if they haven't been.
fn list(s: &mut State, host: &str) {
    if !s.pages.plugins.contains_key(host) {
        ask(s, host);
    }
}

/// Asks for a host's plugins. A list that is there stays until there is another.
fn ask(s: &mut State, host: &str) {
    let Some(client) = s.client.clone() else { return };
    let host = host.to_owned();
    let listed = s.pages.plugins.entry(host.clone()).or_default();
    if matches!(listed, Listed::Failed) {
        *listed = Listed::Loading;
    }
    s.when(client.call(&host, "plugins.list", Value::Null), move |s, answer, _| {
        let listed = s.pages.plugins.entry(host).or_default();
        match answer.ok().and_then(|v| serde_json::from_value(v).ok()) {
            Some(plugins) => *listed = Listed::Plugins(plugins),
            None if matches!(listed, Listed::Plugins(_)) => {}
            None => *listed = Listed::Failed,
        }
    });
}

fn fetch(s: &mut State, key: &Key) {
    let Some(client) = s.client.clone() else { return };
    let Some(frame) = s.pages.frames.get_mut(key) else { return };
    frame.fetches += 1;
    if !matches!(frame.shown, Shown::Page { .. }) {
        frame.shown = Shown::Loading;
    }
    let (key, fetches) = (key.clone(), frame.fetches);
    let ask = json!({ "plugin": key.page.plugin, "slot": "page", "path": page_path(&key.page.path), "query": query_of(&key.page.search), "task_id": null });
    s.when(client.call(&key.host, "plugins.page", ask), move |s, answer, _| {
        if s.pages.frames.get(&key).is_some_and(|f| f.fetches == fetches) {
            fetched(s, &key, answer);
        }
    });
}

fn fetched(s: &mut State, key: &Key, answer: Result<Value, CallError>) {
    let Some(frame) = s.pages.frames.get_mut(key) else { return };
    let page = match answer {
        Ok(page) => page,
        Err(e) => {
            frame.shown = Shown::Failed(e.text);
            return;
        }
    };
    if page["type"] == "redirect" {
        let path = page["path"].as_str().unwrap_or_default().trim_start_matches('/');
        let to = Screen::Page(PageRef { plugin: key.page.plugin.clone(), path: path.to_owned(), search: String::new() });
        let from = Screen::Page(key.page.clone());
        match s.stack.iter_mut().find(|screen| **screen == from) {
            Some(screen) => *screen = to,
            None => s.open(to),
        }
        return;
    }
    let empty = page["empty"].as_bool().unwrap_or_default();
    frame.shown = Shown::Page { title: page["title"].as_str().map(str::to_owned), empty };
    let html = page["html"].as_str().unwrap_or_default();
    if !empty && (frame.loads == 0 || frame.html != html) {
        html.clone_into(&mut frame.html);
        load(key, frame);
    }
}

fn load(key: &Key, frame: &mut Frame) {
    let page = &key.page;
    let context = FrameContext { host: key.host.clone(), plugin: page.plugin.clone(), slot: "page", path: page_path(&page.path), task_id: None };
    let title = if let Shown::Page { title: Some(title), .. } = &frame.shown { title } else { &page.plugin };
    let html = frame_document(&frame.html, &FrameOptions { vars: &frame_vars(), context: &context, base: &frame_base(page), y: frame.scrolled });
    web::load(frame.view, title, &html);
    frame.loads += 1;
}

/// Tells each page of its plugin's events, and of the hosts it runs on.
fn pass_on(s: &mut State) {
    let Some(client) = s.client.clone() else { return };
    let mut hosts: Vec<String> = Vec::new();
    if !s.pages.frames.is_empty() {
        hosts.extend(s.board.hosts.iter().filter(|h| h.connected).map(|h| h.id.clone()));
    }
    for host in &hosts {
        list(s, host);
    }
    let Ui { frames, plugins, .. } = &mut s.pages;
    for (key, frame) in frames.iter_mut().filter(|(_, f)| f.loads > 0) {
        let peers = peers(&s.board, key, plugins);
        for host in peers.as_array().into_iter().flatten().filter_map(|p| p["id"].as_str()) {
            let events = client.plugin_events(host, &key.page.plugin);
            let before = frame.heard.insert(host.to_owned(), events.seq);
            if let Some(event) = events.last.filter(|_| before.is_some_and(|b| b != events.seq)) {
                web::run(frame.view, &deliver_script(&frame_event(&event, host)));
            }
        }
        if frame.peers != peers {
            if !frame.peers.is_null() {
                web::run(frame.view, &deliver_script(&frame_hosts(&peers)));
            }
            frame.peers = peers;
        }
    }
}

/// `pluginPeers` in packages/client/src/logic.ts: a page's own host, then the others its plugin runs on.
fn peers(b: &Board, key: &Key, plugins: &HashMap<String, Listed>) -> Value {
    let runs = |host: &str| matches!(plugins.get(host), Some(Listed::Plugins(p)) if p.iter().any(|p| p.id == key.page.plugin && p.error.is_none()));
    let peer = |id: &str, name: &str| {
        let profiles: Vec<Value> = b.profiles.iter().filter(|p| p.host_id == id).map(|p| json!({ "id": p.id, "name": p.name })).collect();
        json!({ "id": id, "name": name, "self": id == key.host, "profiles": profiles })
    };
    let own = b.hosts.iter().find(|h| h.id == key.host).map_or(key.host.as_str(), |h| &h.name);
    let others = b.hosts.iter().filter(|h| h.id != key.host && h.connected && runs(&h.id));
    std::iter::once(peer(&key.host, own)).chain(others.map(|h| peer(&h.id, &h.name))).collect()
}

/// Has the web view where the page on top is, or none.
fn place(s: &mut State) {
    let on_top = on_top(s).and_then(|key| s.pages.frames.get(&key)).filter(|f| f.loads > 0 && matches!(f.shown, Shown::Page { empty: false, .. }));
    // The shell zooms by the phone's text size; a web view is placed in the window's own points.
    let zoom = s.shell.zoom();
    let placed = on_top.and_then(|f| Some((f.view, f.place?.map(|at| at * zoom))));
    if placed != s.pages.placed {
        s.pages.placed = placed;
        match placed {
            Some((view, rect)) => web::show(view, rect),
            None => web::hide(),
        }
    }
}

/// Does what a page asked, if it is something a page may ask.
fn said(s: &mut State, view: i64, text: &str, tx: &mut Tx) {
    let Some(message) = serde_json::from_str(text).ok().as_ref().and_then(frame_message) else { return };
    let Some(key) = s.pages.frames.iter().find(|(_, f)| f.view == view).map(|(k, _)| k.clone()) else { return };
    let shown = on_top(s).as_ref() == Some(&key);
    let Some(frame) = s.pages.frames.get_mut(&key) else { return };
    let target = match message {
        FrameMessage::Scroll(y) => {
            frame.scrolled = y;
            return;
        }
        FrameMessage::Hosts { id } => return web::run(view, &deliver_script(&frame_reply(&id, Ok(frame.peers.clone())))),
        FrameMessage::Call { id, method, payload, host } => {
            let host = host.unwrap_or_else(|| key.host.clone());
            let plugin = &key.page.plugin;
            let runs = frame.peers.as_array().is_some_and(|peers| peers.iter().any(|p| p["id"] == host.as_str()));
            let Some(client) = s.client.clone().filter(|_| runs) else {
                return web::run(view, &deliver_script(&frame_reply(&id, Err(format!("{plugin} isn't running on host {host}")))));
            };
            let loads = frame.loads;
            let call = client.call(&host, "plugins.call", json!({ "plugin": plugin, "method": method, "payload": payload }));
            return s.when(call, move |s, answer, _| {
                if s.pages.frames.get(&key).is_some_and(|f| f.loads == loads) {
                    web::run(view, &deliver_script(&frame_reply(&id, answer.map_err(|e| e.text))));
                }
            });
        }
        FrameMessage::Open(url) => frame_link(&url),
        FrameMessage::OpenTask(id) => Some(Target::Task(id)),
        FrameMessage::Navigate(path) => target_of_board_path(&path),
    };
    let now = tx.clock();
    if let Some(target) = target.filter(|_| shown && now - frame.moved >= 0.7) {
        frame.moved = now;
        open_target(s, target, true, Some(&key.host), tx);
    }
}

/// Goes where a link leads: in the app when it can, else to the browser, once the person agrees if `ask`.
pub fn open_target(s: &mut State, target: Target, ask: bool, host: Option<&str>, tx: &mut Tx) {
    match target {
        Target::Task(id) => {
            let known = s.board.tasks.values().find(|t| t.id == id).map(|t| t.host_id.clone());
            if let Some(host) = known.or_else(|| host.map(str::to_owned)).or_else(|| s.board.local_host_id.clone()) {
                s.open(Screen::Task(TaskRef { host, id }));
            }
        }
        Target::Page(page) => {
            let path = page_path(&page.path);
            let home = s.board.profiles.iter().find(|p| page.plugin == "docs" && page.search.is_empty() && p.id == path);
            let Some(name) = home.map(|p| p.name.clone()) else { return s.open(Screen::Page(page)) };
            if s.picked_profile.as_ref() != Some(&name) {
                s.picked_project = None;
            }
            s.picked_profile = Some(name);
            s.stack.clear();
            s.sheet = None;
            s.tab = Tab::Docs;
        }
        Target::Web(path) => {
            let url = format!("{}{path}", s.link.url);
            open_link(s, &url, ask, tx);
        }
        Target::External(url) => open_link(s, &url, ask, tx),
    }
}

/// Opens a link out of the app, or puts up the sheet that asks first.
pub fn open_link(s: &mut State, url: &str, ask: bool, tx: &mut Tx) {
    if ask {
        s.sheet = Some(Sheet::AskLink(url.to_owned()));
    } else {
        open_in_browser(url, tx);
    }
}

pub fn open_in_browser(url: &str, tx: &mut Tx) {
    if openable(url) {
        let _refused = tx.open_url(url);
    }
}

/// Opens a link of a message's. True when it opened in the app.
pub fn open_message_link(s: &mut State, link: &str, tx: &mut Tx) -> bool {
    let Some(target) = message_link(link, &s.link.url) else { return false };
    let inside = matches!(target, Target::Task(_) | Target::Page(_));
    open_target(s, target, false, None, tx);
    inside
}

/// A `huntaway://` link from another app: `huntaway://t/<id>`, or a plugin's page as `huntaway://docs/…`.
pub fn on_open_url(s: &mut State, url: &str, _tx: &mut Tx) {
    let Some(rest) = url.strip_prefix("huntaway://") else { return };
    let (path, search) = rest.split('#').next().and_then(|r| r.split_once('?')).unwrap_or((rest, ""));
    let target = target_of_path(&format!("/{}", path.trim_start_matches('/')), search);
    if matches!(target, Target::Task(_) | Target::Page(_)) {
        s.pages.link = Some(target);
    }
}

/// The board's colours as a page's CSS knows them (`frameVars` in apps/mobile/src/theme.ts).
fn frame_vars() -> String {
    let hex = Color::hex;
    let status = |s| hex(theme::status_color(s));
    let vars = [
        ("bg", hex(theme::bg())),
        ("panel", hex(theme::panel())),
        ("panel-2", hex(theme::panel2())),
        ("raised", hex(theme::raised())),
        ("line", hex(theme::line())),
        ("line-strong", hex(theme::line_strong())),
        ("fg", hex(theme::fg())),
        ("muted", hex(theme::muted())),
        ("faint", hex(theme::faint())),
        ("accent", hex(theme::accent())),
        ("accent-strong", hex(theme::accent_strong())),
        ("st-todo", status(Status::Todo)),
        ("st-progress", status(Status::InProgress)),
        ("st-attention", status(Status::NeedsAttention)),
        ("st-review", status(Status::InReview)),
        ("st-merge", status(Status::ReadyForMerge)),
        ("st-done", status(Status::Done)),
        ("st-backlog", status(Status::Backlog)),
    ];
    let colours: String = vars.iter().map(|(name, value)| format!("--color-{name}:{value};")).collect();
    format!(
        "color-scheme:dark;{colours}--font-sans:system-ui,-apple-system,'Segoe UI',Roboto,sans-serif;\
         --font-mono:ui-monospace,Menlo,'Roboto Mono',monospace"
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use huntaway_client::{Client, Pending};

    use super::*;
    use crate::scenes::{self, STUDIO};

    type Calls = Arc<Mutex<Vec<(String, Value)>>>;

    /// The scenes' board, whose docs plugin has a page for every path but `old`, which is `new` now.
    fn board() -> (State, Calls) {
        let mut s = State::default();
        scenes::board(&mut s);
        s.pages = Ui::default();
        s.board = Arc::new(Board { hosts: s.board.hosts.iter().filter(|h| h.local).cloned().collect(), ..(*s.board).clone() });
        let calls = Calls::default();
        let seen = calls.clone();
        s.client = Some(Client::fake((*s.board).clone(), move |_, method, payload| {
            seen.lock().expect("no test thread panicked").push((method.to_owned(), payload.clone()));
            Pending::ready(Ok(match method {
                "plugins.list" => json!([{ "id": "docs", "name": "Docs", "error": null }]),
                "plugins.page" if payload["path"] == "old" => json!({ "type": "redirect", "path": "/new" }),
                "plugins.page" => json!({ "type": "html", "title": format!("At {}", payload["path"]), "html": "<p>", "empty": false }),
                _ => Value::Null,
            }))
        }));
        (s, calls)
    }

    fn page(path: &str) -> PageRef {
        PageRef { plugin: "docs".into(), path: path.into(), search: String::new() }
    }

    fn settle(s: &mut State, clock: f64) {
        for _ in 0..4 {
            s.sync(scenes::NOW, &mut Tx::at(clock));
        }
    }

    fn view_of(s: &State, path: &str) -> i64 {
        s.pages.frames.iter().find(|(k, _)| k.page.path == path).map(|(_, f)| f.view).expect("an open page")
    }

    fn says(s: &mut State, path: &str, clock: f64, message: Value) {
        let view = view_of(s, path);
        said(s, view, &message.to_string(), &mut Tx::at(clock));
    }

    #[test]
    fn the_docs_tab_shows_the_profiles_documents_and_keeps_them_while_another_tab_is_up() {
        let (mut s, calls) = board();
        settle(&mut s, 0.0);
        assert!(calls.lock().expect("calls").is_empty());
        s.tab = Tab::Docs;
        settle(&mut s, 0.0);
        let asked = json!({ "plugin": "docs", "slot": "page", "path": "work", "query": {}, "task_id": null });
        assert_eq!(*calls.lock().expect("calls"), [("plugins.list".to_owned(), Value::Null), ("plugins.page".to_owned(), asked)]);
        let view = view_of(&s, "work");
        s.tab = Tab::Inbox;
        settle(&mut s, 0.0);
        assert_eq!(view_of(&s, "work"), view);
    }

    #[test]
    fn a_page_is_let_go_when_closed_and_one_that_moved_is_replaced() {
        let (mut s, _) = board();
        s.open(Screen::Page(page("old")));
        settle(&mut s, 0.0);
        assert_eq!(s.stack, [Screen::Page(page("new"))]);
        assert_eq!(s.pages.frames.len(), 1);
        assert!(matches!(&s.pages.frames.values().next().expect("a page").shown, Shown::Page { title: Some(t), .. } if t == "At \"new\""));
        s.back();
        settle(&mut s, 0.0);
        assert!(s.pages.frames.is_empty());
    }

    #[test]
    fn a_page_leads_somewhere_only_while_it_is_on_top_and_not_twice_at_once() {
        let (mut s, _) = board();
        s.open(Screen::Page(page("a")));
        settle(&mut s, 0.0);
        let task = |id: &str| json!({ "iaPlugin": { "kind": "openTask", "id": id } });
        says(&mut s, "a", 10.0, task(scenes::TASK));
        assert_eq!(s.stack.last(), Some(&Screen::Task(scenes::task_ref(scenes::TASK))));
        says(&mut s, "a", 20.0, json!({ "iaPlugin": { "kind": "navigate", "path": "/docs/b" } }));
        assert_eq!(s.stack.len(), 2);

        s.back();
        says(&mut s, "a", 10.5, task("t-170"));
        assert_eq!(s.stack.len(), 1);
        says(&mut s, "a", 11.0, json!({ "iaOpen": "https://example.com/" }));
        assert_eq!(s.sheet, Some(Sheet::AskLink("https://example.com/".into())));
        says(&mut s, "a", 20.0, task("t-170"));
        assert_eq!(s.stack.len(), 1);
    }

    #[test]
    fn a_page_calls_its_plugin_only_on_hosts_it_runs_on() {
        let (mut s, calls) = board();
        s.open(Screen::Page(page("a")));
        settle(&mut s, 0.0);
        let call = |host: &str| json!({ "iaPlugin": { "kind": "call", "id": 1, "method": "doc.list", "payload": 7, "host": host } });
        calls.lock().expect("calls").clear();
        says(&mut s, "a", 0.0, call("elsewhere"));
        assert!(calls.lock().expect("calls").is_empty());
        says(&mut s, "a", 0.0, call(STUDIO));
        assert_eq!(*calls.lock().expect("calls"), [("plugins.call".to_owned(), json!({ "plugin": "docs", "method": "doc.list", "payload": 7 }))]);
    }

    #[test]
    fn a_page_android_ended_is_loaded_again_when_it_is_read_again() {
        let (mut s, _) = board();
        s.open(Screen::Page(page("a")));
        settle(&mut s, 0.0);
        let key = Key { host: STUDIO.into(), page: page("a") };
        assert_eq!(s.pages.frames[&key].loads, 1);
        let view = view_of(&s, "a");
        assert!(hear(&mut s, web::Told::Gone(view), &mut Tx::at(0.0)));
        assert!(matches!(s.pages.frames[&key].shown, Shown::Stopped));
        hear(&mut s, web::Told::Reset, &mut Tx::at(0.0));
        assert_eq!(s.pages.frames[&key].loads, 1, "there is nothing to show in a new activity either");

        fetch(&mut s, &key);
        settle(&mut s, 0.0);
        assert!(matches!(s.pages.frames[&key].shown, Shown::Page { .. }));
        assert_eq!(s.pages.frames[&key].loads, 2, "the same page, in a new web view");
    }

    #[test]
    fn a_host_that_is_back_is_asked_for_its_plugins_again() {
        let (mut s, _) = board();
        let answers = Arc::new(Mutex::new(Vec::new()));
        let asked = answers.clone();
        s.client = Some(Client::fake((*s.board).clone(), move |_, method, _| {
            let (tx, pending) = Pending::channel();
            if method == "plugins.list" {
                asked.lock().expect("answers").push(tx);
            }
            pending
        }));
        let turn = |s: &mut State, session: Session| {
            Arc::make_mut(&mut s.board).sessions.insert(STUDIO.into(), session);
            lives(s);
        };
        let answer = |s: &mut State, with: Result<Value, CallError>| {
            answers.lock().expect("answers").pop().expect("a call").send(with).expect("someone waits");
            settle(s, 0.0);
        };
        let error = |s: &State| match plugins(s, STUDIO) {
            Listed::Plugins(p) => p[0].error.clone(),
            other => panic!("{other:?}"),
        };
        let away = || Session::Offline("It went away.".into());
        turn(&mut s, Session::Live);
        list(&mut s, STUDIO);
        list(&mut s, STUDIO);
        assert_eq!(answers.lock().expect("answers").len(), 1, "asked once while it stays");
        answer(&mut s, Ok(json!([{ "id": "docs", "name": "Docs", "error": "It didn't start." }])));

        turn(&mut s, away());
        turn(&mut s, Session::Live);
        assert!(error(&s).is_some(), "the old list shows until there is another");
        answer(&mut s, Err(CallError { tag: "Offline".into(), text: "It went away.".into() }));
        assert!(error(&s).is_some(), "and when there is none");

        turn(&mut s, away());
        turn(&mut s, Session::Live);
        answer(&mut s, Ok(json!([{ "id": "docs", "name": "Docs", "error": null }])));
        assert_eq!(error(&s), None);
    }

    #[test]
    fn links_from_outside_open_tasks_and_pages_and_nothing_else() {
        let (mut s, _) = board();
        let mut tx = Tx::at(0.0);
        for url in ["https://example.com/t/a", "huntaway://settings", "huntaway://"] {
            on_open_url(&mut s, url, &mut tx);
            assert_eq!(s.pages.link, None, "{url}");
        }
        on_open_url(&mut s, &format!("huntaway://t/{}", scenes::TASK), &mut tx);
        settle(&mut s, 0.0);
        assert_eq!(s.stack, [Screen::Task(scenes::task_ref(scenes::TASK))]);
        on_open_url(&mut s, "huntaway://docs/work", &mut tx);
        settle(&mut s, 0.0);
        assert_eq!((s.tab, s.stack.len()), (Tab::Docs, 0));
    }

    #[test]
    fn the_link_that_launched_the_app_waits_for_the_kept_board() {
        let mut s = State::default();
        on_open_url(&mut s, "huntaway://t/t-1", &mut Tx::at(0.0));
        let link = huntaway_client::BoardLink { url: "http://127.0.0.1:1".into(), token: String::new() };
        s.begin(crate::keep::Kept { link: Some(link), profile: None });
        assert_eq!(s.pages.link, Some(Target::Task("t-1".into())));
    }
}
