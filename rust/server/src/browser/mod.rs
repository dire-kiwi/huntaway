//! A task's web browser: a page of the board's own headless Chrome, or a pane of the user's desktop app.

pub mod cdp;
mod chrome;
pub mod html;
pub mod install;
pub mod page;
mod snapshot;
pub mod tools;
mod view;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::task::AbortHandle;

use self::cdp::{Cdp, Done, Page, text};
use self::chrome::{Chrome, Launch};
use self::page::web_address;
use crate::app::{App, Inner};
use crate::contract::types::{BrowserOpenPayload, BrowserPage, BrowserRole};
use crate::error::{Res, not_found};
use crate::platform::lock::held;
use crate::platform::text::{clip, random_hex, secs};
use crate::tasks::repo;

pub use self::view::socket;

const BLANK: &str = "about:blank";
const TICKET: Duration = secs(60);
/// How long a page nobody looks at or uses is kept.
const IDLE: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Size {
    width: i64,
    height: i64,
}
const DEFAULT_SIZE: Size = Size { width: 1280, height: 800 };
impl Size {
    fn of(width: i64, height: i64) -> Self {
        Self { width: width.clamp(200, 3840), height: height.clamp(150, 2160) }
    }
    fn set(self, page: &Page) {
        let size = json!({"width": self.width, "height": self.height, "deviceScaleFactor": 1, "mobile": false});
        page.tell("Emulation.setDeviceMetricsOverride", &size);
    }
}

struct Running {
    chrome: Chrome,
    proxy: Option<String>,
}
impl Running {
    fn is_open(&self) -> bool {
        self.chrome.cdp.why_closed().is_none()
    }
}

/// A page of Chrome's that closes with this.
struct Target {
    id: String,
    page: Page,
}
impl Target {
    async fn open(cdp: &Cdp) -> Done<Self> {
        let made = cdp.send("Target.createTarget", json!({"url": BLANK, "newWindow": true}), None, secs(30)).await?;
        // It closes, whatever goes wrong from here.
        let mut target = Self { id: text(&made, "targetId").into(), page: Page { cdp: cdp.clone(), session: None } };
        let session = cdp.send("Target.attachToTarget", json!({"targetId": target.id, "flatten": true}), None, secs(30)).await?;
        target.page.session = Some(text(&session, "sessionId").into());
        page::prepare(&target.page).await?;
        Ok(target)
    }
}
impl Drop for Target {
    fn drop(&mut self) {
        self.page.cdp.tell("Target.closeTarget", &json!({"targetId": self.id}), None);
    }
}

/// The task's page in the headless Chrome.
struct Headless {
    target: Target,
    running: Arc<Running>,
    gone: watch::Sender<bool>,
    follows: AbortHandle,
}
impl Headless {
    fn end(&self) {
        self.gone.send_replace(true);
        self.follows.abort();
        self.target.page.cdp.tell("Target.closeTarget", &json!({"targetId": self.target.id}), None);
    }
}

#[derive(Clone)]
struct Pane {
    id: u64,
    page: Page,
}
struct Now {
    headless: Option<Arc<Headless>>,
    desktop: Option<Pane>,
    used: Instant,
    viewers: usize,
    /// What a dialog of the page said, until an agent hears of it.
    dialog: Option<String>,
}
struct Tab {
    info: watch::Sender<BrowserPage>,
    size: watch::Sender<Size>,
    /// Counts the panes that took it over.
    taken: watch::Sender<u64>,
    now: Mutex<Now>,
    /// One at a time opens its page.
    opening: tokio::sync::Mutex<()>,
}
impl Tab {
    fn new() -> Self {
        Self {
            info: watch::Sender::new(BrowserPage { url: BLANK.into(), ..BrowserPage::default() }),
            size: watch::Sender::new(DEFAULT_SIZE),
            taken: watch::Sender::default(),
            now: Mutex::new(Now { headless: None, desktop: None, used: Instant::now(), viewers: 0, dialog: None }),
            opening: tokio::sync::Mutex::default(),
        }
    }
    fn touch(&self) {
        held(&self.now).used = Instant::now();
    }
    fn change(&self, f: impl FnOnce(&mut BrowserPage)) {
        self.info.send_if_modified(|info| {
            let was = info.clone();
            f(info);
            *info != was
        });
    }
    fn went_to(&self, url: &str) {
        if is_kept(url) {
            self.change(|info| info.url = url.into());
        }
    }
    /// Asks the page where it is.
    async fn refresh(&self, page: &Page) {
        if let Ok((url, title)) = page::about(page).await {
            self.went_to(&url);
            self.change(|info| info.title = title);
        }
    }
    fn close(&self) {
        let mut now = held(&self.now);
        if let Some(headless) = now.headless.take() {
            now.dialog = None;
            headless.end();
        }
    }
}

struct Ticket {
    task: String,
    role: BrowserRole,
    width: Option<i64>,
    height: Option<i64>,
    url: Option<String>,
    made: Instant,
}

#[derive(Default)]
pub struct State {
    pub install: install::State,
    tabs: Mutex<HashMap<String, Arc<Tab>>>,
    tickets: Mutex<HashMap<String, Ticket>>,
    running: Mutex<Option<Arc<Running>>>,
    /// Held while Chrome is started or stopped.
    chrome: tokio::sync::Mutex<()>,
    /// How many pages are being opened, or are there for something passing.
    busy: AtomicUsize,
    panes: AtomicU64,
}
struct Busy<'a>(&'a AtomicUsize);
impl<'a> Busy<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl State {
    fn tab(&self, task: &str) -> Arc<Tab> {
        held(&self.tabs).entry(task.to_owned()).or_insert_with(|| Arc::new(Tab::new())).clone()
    }
    fn known(&self, task: &str) -> Option<Arc<Tab>> {
        held(&self.tabs).get(task).cloned()
    }
    fn running(&self) -> Option<Arc<Running>> {
        held(&self.running).clone()
    }
}

/// An address worth opening again.
fn is_kept(url: &str) -> bool {
    url == BLANK || (!url.is_empty() && web_address(url).as_deref() == Some(url))
}
fn proxy(app: &Inner) -> Option<String> {
    app.read(|t| crate::settings::store::get(t, "socks_proxy")).ok().flatten().filter(|p| !p.is_empty())
}

async fn chrome(app: &App) -> Done<Arc<Running>> {
    let s = &app.browsers;
    let _one = s.chrome.lock().await;
    let proxy = proxy(app);
    if let Some(running) = s.running() {
        if running.is_open() && running.proxy == proxy {
            return Ok(running);
        }
        held(&s.running).take();
        running.chrome.stop().await;
    }
    let executable = install::executable(app).await?;
    let folder = app.dir.file("browser/profile");
    let _ = std::fs::create_dir_all(&folder);
    let launch = Launch { executable: &executable, profile_dir: &folder.to_string_lossy(), sandbox: app.config.chrome_sandbox, proxy: proxy.as_deref() };
    let chrome = chrome::start(&launch);
    let mut events = chrome.cdp.events();
    if let Err(why) = chrome.cdp.send("Browser.getVersion", json!({}), None, secs(20)).await {
        chrome.stop().await;
        let mut said = chrome.last_said();
        let sandbox = said.to_lowercase().contains("sandbox");
        let hint = if sandbox { " Chrome's sandbox can't start here: set HUNTAWAY_CHROME_SANDBOX=0 in the server's environment." } else { "" };
        if !said.is_empty() {
            said = format!(" ({said})");
        }
        return Err(format!("The headless browser didn't start: {why}{said}.{hint}"));
    }
    chrome.cdp.tell("Target.setDiscoverTargets", &json!({"discover": true}), None);
    let running = Arc::new(Running { chrome, proxy });
    held(&s.running).replace(running.clone());
    let (app, cdp) = (app.clone(), running.chrome.cdp.clone());
    tokio::spawn(async move {
        let mut waiting = HashMap::new();
        while let Some(e) = events.recv().await {
            popup(&app, &cdp, &mut waiting, &e);
        }
    });
    Ok(running)
}

/// A page opened by another (a link to a new window) opens in that one instead, as a task has one page. `waiting` has those
/// whose address isn't known yet, and what opened them.
fn popup(app: &App, cdp: &Cdp, waiting: &mut HashMap<String, String>, e: &cdp::Event) {
    if e.method == "Target.targetDestroyed" {
        waiting.remove(text(&e.params, "targetId"));
        return;
    }
    let info = &e.params["targetInfo"];
    if text(info, "type") != "page" {
        return;
    }
    let id = text(info, "targetId");
    let opener = match e.method.as_str() {
        "Target.targetCreated" => Some(text(info, "openerId").to_owned()).filter(|o| !o.is_empty()),
        "Target.targetInfoChanged" => waiting.get(id).cloned(),
        _ => None,
    };
    let Some(opener) = opener else { return };
    let Some(to) = web_address(text(info, "url")) else {
        waiting.insert(id.into(), opener);
        return;
    };
    waiting.remove(id);
    cdp.tell("Target.closeTarget", &json!({"targetId": id}), None);
    let pages: Vec<_> = held(&app.browsers.tabs).values().filter_map(|t| held(&t.now).headless.clone()).collect();
    if let Some(headless) = pages.into_iter().find(|h| h.target.id == opener) {
        tokio::spawn(async move { page::navigate(&headless.target.page, &to).await });
    }
}

/// Keeps what is known of the page as it goes places; a headless one has its dialogs accepted, as nobody could.
async fn follow(tab: &Arc<Tab>, page: &Page, headless: bool) -> AbortHandle {
    let mut events = page.events();
    let tree = page.send("Page.getFrameTree", json!({})).await.unwrap_or_default();
    let main = text(&tree["frameTree"]["frame"], "id").to_owned();
    tab.refresh(page).await;
    let (tab, page) = (tab.clone(), page.clone());
    let following = async move {
        while let Some(e) = events.next().await {
            let is_main = text(&e.params, "frameId") == main;
            match e.method.as_str() {
                "Page.frameNavigated" if e.params["frame"].is_object() && e.params["frame"]["parentId"].is_null() => {
                    let frame = &e.params["frame"];
                    held(&tab.now).dialog = None;
                    match text(frame, "unreachableUrl") {
                        "" => tab.went_to(&format!("{}{}", text(frame, "url"), text(frame, "urlFragment"))),
                        failed => tab.went_to(failed),
                    }
                }
                "Page.navigatedWithinDocument" if is_main => {
                    tab.went_to(text(&e.params, "url"));
                    tab.refresh(&page).await;
                }
                "Page.frameStartedLoading" if is_main => tab.change(|info| info.loading = true),
                "Page.frameStoppedLoading" if is_main => {
                    tab.change(|info| info.loading = false);
                    tab.refresh(&page).await;
                }
                "Page.domContentEventFired" => tab.refresh(&page).await,
                "Page.javascriptDialogOpening" if headless => {
                    held(&tab.now).dialog = Some(clip(&format!("{}: {}", text(&e.params, "type"), text(&e.params, "message")), 500));
                    page.tell("Page.handleJavaScriptDialog", &json!({"accept": true}));
                }
                _ => {}
            }
        }
    };
    tokio::spawn(following).abort_handle()
}

/// Whose page it is: the headless Chrome's, or the user's desktop app's.
enum Open {
    Headless(Arc<Headless>),
    Desktop(Page),
}
impl Open {
    fn page(&self) -> &Page {
        match self {
            Self::Headless(h) => &h.target.page,
            Self::Desktop(page) => page,
        }
    }
}

/// The task's page, opened if it isn't: at the address it was at, else at `url`.
async fn open(app: &App, task: &str, url: Option<&str>) -> Done<Open> {
    let s = &app.browsers;
    let tab = s.tab(task);
    tab.touch();
    let there = || {
        let mut now = held(&tab.now);
        if let Some(pane) = &now.desktop {
            return Some(Open::Desktop(pane.page.clone()));
        }
        let headless = now.headless.take()?;
        if headless.running.is_open() && headless.running.proxy == proxy(app) {
            now.headless = Some(headless.clone());
            return Some(Open::Headless(headless));
        }
        headless.end();
        None
    };
    if let Some(open) = there() {
        return Ok(open);
    }
    let _busy = Busy::new(&s.busy);
    let _one = tab.opening.lock().await;
    if let Some(open) = there() {
        return Ok(open);
    }
    let running = chrome(app).await?;
    let target = Target::open(&running.chrome.cdp).await?;
    let was = tab.info.borrow().url.clone();
    tab.size.borrow().set(&target.page);
    let follows = follow(&tab, &target.page, true).await;
    let headless = Arc::new(Headless { target, running, gone: watch::Sender::default(), follows });
    let pane = {
        let mut now = held(&tab.now);
        now.used = Instant::now();
        if now.desktop.is_none() {
            now.headless = Some(headless.clone());
        }
        now.desktop.clone()
    };
    if let Some(pane) = pane {
        headless.end();
        return Ok(Open::Desktop(pane.page));
    }
    let load = if was != BLANK && is_kept(&was) { Some(was.as_str()) } else { url };
    if let Some(load) = load {
        // One that doesn't load says so itself, on the page.
        let _ = page::navigate(&headless.target.page, load).await;
    }
    Ok(Open::Headless(headless))
}

/// A page for something passing, closed with the target it gives.
async fn scratch<T>(app: &App, work: impl AsyncFnOnce(&Page) -> Done<T>) -> Done<T> {
    let _busy = Busy::new(&app.browsers.busy);
    let running = chrome(app).await?;
    let target = Target::open(&running.chrome.cdp).await?;
    work(&target.page).await
}

pub struct Shown {
    pub page: BrowserPage,
    pub in_desktop: bool,
}
/// What the task's browser shows, if it is open.
pub fn shown(app: &Inner, task: &str) -> Option<Shown> {
    let tab = app.browsers.known(task)?;
    let now = held(&tab.now);
    let in_desktop = now.desktop.is_some();
    (in_desktop || now.headless.is_some()).then(|| Shown { page: tab.info.borrow().clone(), in_desktop })
}
pub fn status(app: &Inner, task: &str) -> Res<Option<BrowserPage>> {
    app.read(|t| repo::get(t, task))?.ok_or_else(|| not_found("task", task))?;
    Ok(shown(app, task).map(|s| s.page))
}
fn close(app: &Inner, task: &str) {
    if let Some(tab) = app.browsers.known(task) {
        tab.close();
    }
}
fn take_dialog(app: &Inner, task: &str) -> Option<String> {
    held(&app.browsers.known(task)?.now).dialog.take()
}

/// A pass for one connection to the task's browser: to look at it, or to be it.
pub fn ticket(app: &Inner, role: BrowserRole, asked: BrowserOpenPayload) -> Res<Value> {
    app.read(|t| repo::get(t, &asked.task_id))?.ok_or_else(|| not_found("task", &asked.task_id))?;
    let mut tickets = held(&app.browsers.tickets);
    tickets.retain(|_, t| t.made.elapsed() < TICKET);
    let ticket = random_hex(24);
    let BrowserOpenPayload { task_id: task, width, height, url } = asked;
    tickets.insert(ticket.clone(), Ticket { task, role, width, height, url, made: Instant::now() });
    Ok(json!({"ticket": ticket}))
}

/// Closes the pages nobody has used for that long, and Chrome once it has none.
async fn reap(app: &Inner, idle: Duration) {
    let s = &app.browsers;
    if s.running().is_none() {
        return;
    }
    let tabs: Vec<_> = held(&s.tabs).values().cloned().collect();
    for tab in &tabs {
        let is_idle = {
            let now = held(&tab.now);
            now.viewers == 0 && now.used.elapsed() > idle
        };
        if is_idle {
            tab.close();
        }
    }
    let _one = s.chrome.lock().await;
    if s.busy.load(Ordering::SeqCst) == 0 && !tabs.iter().any(|t| held(&t.now).headless.is_some()) {
        stop(s).await;
    }
}
async fn stop(s: &State) {
    let running = held(&s.running).take();
    if let Some(running) = running {
        running.chrome.stop().await;
    }
}
/// Ends a Chrome that goes through another proxy than the settings say.
async fn follow_proxy(app: &Inner) {
    let s = &app.browsers;
    let _one = s.chrome.lock().await;
    if s.running().is_some_and(|r| r.proxy != proxy(app)) {
        stop(s).await;
    }
}
/// Has Chrome end with the server, so that it writes down what it knows.
pub async fn end(app: &Inner) {
    stop(&app.browsers).await;
}

pub async fn tending(app: App) -> Res<()> {
    let mut each = tokio::time::interval(secs(60));
    let mut watch = app.events.watch(None);
    loop {
        tokio::select! {
            _ = each.tick() => reap(&app, IDLE).await,
            event = watch.live.recv() => match event {
                Some(e) if e["type"] == "settings_changed" => follow_proxy(&app).await,
                Some(_) => {}
                None => {
                    watch = app.events.watch(None);
                    follow_proxy(&app).await;
                }
            },
        }
    }
}

#[cfg(test)]
mod tests;
