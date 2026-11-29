//! `Browsers` (apps/server/src/browser/Browsers.ts): each task's web browser, one page per task, which its agent drives
//! and the board shows beside the thread. The page is in one of two places:
//!
//! - **The desktop app's pane**, while the app shows the task on this host: its <webview>, driven through the app's
//!   relay of its debugger (the socket's `desktop` role). It is the user's own browser, so it is the one the agent
//!   uses then.
//! - **Otherwise a headless Chrome on this host** ([`super::install`], one process for every task, one page each),
//!   which the board's viewers watch and use as a stream (the `view` role, [`super::viewer`]).
//!
//! The page's address carries over when it moves: a desktop pane that attaches loads the address the headless page was
//! on (and that page closes); once the pane goes, the next use opens a headless page at the pane's last address. A
//! headless page nobody has used or watched for 30 minutes closes; Chrome exits once it has no pages. The headless
//! Chrome reaches pages through the host's SOCKS proxy (`socks_proxy`) when it has one; changing it closes Chrome, and
//! each page opens again where it was when it's next used or watched. The profile is `<data>/browser/profile`, as the
//! TypeScript host's.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::rpc::browser::{BrowserPage, BrowserRole, BrowserServerFrame};
use huntaway_shared::browser_url::browser_url;
use huntaway_shared::pane_parts::PaneJoin;
use huntaway_store::rows::settings::host_settings;
use huntaway_store::rows::task;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use super::cdp::{Cdp, CdpPage, record, str_of};
use super::chrome::{ChromeLaunch, ChromeProcess, last_said};
use super::install::{ChromeInstall, Installing};
use super::page::{self, Go, navigate, page_info, prepare_page};
use super::viewer::{ViewerTab, relay_viewer};
use super::{BrowserError, Signal};
use crate::terminal::{Incoming, Outgoing};

/// How long a ticket opens the socket.
pub const TICKET_FOR: Duration = Duration::from_secs(60);
/// A headless page unused and unwatched this long closes.
pub const IDLE: Duration = Duration::from_secs(30 * 60);
pub const REAP_EVERY: Duration = Duration::from_secs(60);
const BLANK: &str = "about:blank";

/// A page's size in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: i64,
    pub height: i64,
}

/// The headless page's size until a viewer gives its own.
pub const DEFAULT_SIZE: Size = Size {
    width: 1280,
    height: 800,
};

/// Where a task's page is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserBackend {
    Headless,
    Desktop,
}

/// A task's page, to drive.
#[derive(Clone)]
pub struct TaskPage {
    pub page: CdpPage,
    pub backend: BrowserBackend,
}

/// What the agent is told of the task's browser.
#[derive(Debug, Clone, PartialEq)]
pub struct BrowserState {
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub backend: BrowserBackend,
    /// Viewers watching the stream now (the desktop pane counts as one).
    pub watching: i64,
    /// The last dialog (alert, confirm, prompt) the headless page showed, which was accepted for it.
    pub dialog: Option<String>,
}

/// A viewer's page size in CSS pixels, and where a browser the task doesn't have yet starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewQuery {
    pub width: i64,
    pub height: i64,
    pub url: Option<String>,
}

/// What a viewer's ticket may say of its socket's [`ViewQuery`] (`browser.open`'s, for a relayed socket).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewStart {
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub url: Option<String>,
}

struct Headless {
    /// The Chrome it is in (`Running::id`).
    chrome: u64,
    target_id: String,
    page: CdpPage,
    /// Its page's tracking, stopped with it.
    tasks: Mutex<Vec<AbortHandle>>,
    /// Done once the page is gone (closed, or its Chrome closed): its viewers are let go.
    gone: Signal,
}

struct Pane {
    id: u64,
    page: CdpPage,
}

#[derive(Clone)]
struct Tab {
    headless: Option<Arc<Headless>>,
    desktop: Option<Arc<Pane>>,
    info: Arc<watch::Sender<BrowserPage>>,
    /// Done when a desktop pane takes the tab, which ends the stream's viewers.
    taken: Signal,
    used_at: Instant,
    viewers: i64,
    dialog: Option<String>,
    /// The page's size, the last viewer's to ask: every viewer follows it, to map its pointer onto the page.
    size: Arc<watch::Sender<Size>>,
}

struct Running {
    /// Counts Chrome's starts: a page of an earlier one is gone.
    id: u64,
    chrome: ChromeProcess,
    /// The SOCKS proxy it was started with.
    proxy: Option<String>,
    tasks: Mutex<Vec<AbortHandle>>,
}

struct Ticket {
    task: String,
    role: BrowserRole,
    start: ViewStart,
    expires: Instant,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `keptAddress`: whether an address is one the tab keeps as where its page is: a web page, or blank. Chrome's error
/// page isn't (the address that failed is), nor anything a pane reports that a viewer mustn't open again (`file:`).
pub fn kept_address(url: &str) -> bool {
    url == BLANK || (!url.is_empty() && browser_url(url).as_deref() == Some(url))
}

/// `sizeOf`: a viewer's size, within reason.
pub fn size_of(w: f64, h: f64) -> Size {
    Size {
        width: (w.round() as i64).clamp(200, 3840),
        height: (h.round() as i64).clamp(150, 2160),
    }
}

pub(super) async fn set_size(page: &CdpPage, s: Size) {
    let _ = page
        .send(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": s.width, "height": s.height, "deviceScaleFactor": 1, "mobile": false}),
        )
        .await;
}

/// Read the page's address (when it's one to keep) and title into `info`, when they changed.
pub(super) async fn refresh(page: &CdpPage, info: &watch::Sender<BrowserPage>) {
    let Ok(i) = page_info(page).await else {
        return;
    };
    info.send_if_modified(|p| {
        let url = if kept_address(&i.url) {
            i.url.clone()
        } else {
            p.url.clone()
        };
        if url == p.url && i.title == p.title {
            return false;
        }
        p.url = url;
        p.title = i.title.clone();
        true
    });
}

/// A frame to a viewer as JSON.
pub(super) fn frame(f: &BrowserServerFrame) -> Outgoing {
    Outgoing::Text(serde_json::to_string(f).unwrap_or_default())
}

pub struct Browsers {
    me: Weak<Browsers>,
    db: Arc<Db>,
    install: Arc<ChromeInstall>,
    profile_dir: PathBuf,
    sandbox: bool,
    tabs: Mutex<HashMap<String, Tab>>,
    running: Mutex<Option<Arc<Running>>>,
    lock: tokio::sync::Mutex<()>,
    chrome_lock: tokio::sync::Mutex<()>,
    tickets: Mutex<HashMap<String, Ticket>>,
    pane_ids: AtomicU64,
    chrome_ids: AtomicU64,
    /// The scratch pages open ([`Browsers::scratch`]), which keep Chrome up.
    scratches: AtomicI64,
}

impl Browsers {
    /// The tasks' browsers of the data folder `data_dir` (profile `<data_dir>/browser/profile`), with Chrome from
    /// `install`; `sandbox` false is `HUNTAWAY_CHROME_SANDBOX=0`.
    pub fn new(
        db: Arc<Db>,
        data_dir: &std::path::Path,
        install: Arc<ChromeInstall>,
        sandbox: bool,
    ) -> Arc<Browsers> {
        Arc::new_cyclic(|me| Browsers {
            me: me.clone(),
            db,
            install,
            profile_dir: data_dir.join("browser").join("profile"),
            sandbox,
            tabs: Mutex::default(),
            running: Mutex::default(),
            lock: tokio::sync::Mutex::new(()),
            chrome_lock: tokio::sync::Mutex::new(()),
            tickets: Mutex::default(),
            pane_ids: AtomicU64::new(0),
            chrome_ids: AtomicU64::new(0),
            scratches: AtomicI64::new(0),
        })
    }

    /// Whether runs get the `browser` server: a headless Chrome can run here.
    pub fn can_run(&self) -> bool {
        self.install.can_run()
    }

    /// The download of the headless Chrome going, if one is.
    pub fn installing(&self) -> Option<Installing> {
        self.install.installing()
    }

    fn proxy(&self) -> Option<String> {
        self.db
            .read(host_settings)
            .ok()
            .and_then(|s| s.socks_proxy)
            .filter(|p| !p.is_empty())
    }

    /// The task is on this board, or `TaskNotFound`.
    pub fn task_exists(&self, id: &str) -> Result<(), BrowserError> {
        match self.db.read(|c| task::get(c, id)) {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(BrowserError::TaskNotFound(id.to_owned())),
            Err(e) => Err(BrowserError::Cdp(e.to_string())),
        }
    }

    fn get_tab(&self, task: &str) -> Option<Tab> {
        lock(&self.tabs).get(task).cloned()
    }

    fn set_tab(&self, task: &str, f: impl FnOnce(&mut Tab)) {
        if let Some(t) = lock(&self.tabs).get_mut(task) {
            f(t);
        }
    }

    /// The task's tab, made (with no page) if it has none.
    fn tab_of(&self, task: &str) -> Tab {
        lock(&self.tabs)
            .entry(task.to_owned())
            .or_insert_with(|| Tab {
                headless: None,
                desktop: None,
                info: Arc::new(
                    watch::channel(BrowserPage {
                        url: BLANK.into(),
                        title: String::new(),
                        loading: false,
                    })
                    .0,
                ),
                taken: Signal::default(),
                used_at: Instant::now(),
                viewers: 0,
                dialog: None,
                size: Arc::new(watch::channel(DEFAULT_SIZE).0),
            })
            .clone()
    }

    fn touch(&self, task: &str) {
        self.set_tab(task, |t| t.used_at = Instant::now());
    }

    /// Close a page of a Chrome: its tracking stops, and its viewers are let go.
    fn page_gone(h: &Headless) {
        for t in lock(&h.tasks).drain(..) {
            t.abort();
        }
        h.gone.fire();
    }

    /// Close Chrome: its pages are gone, then it is asked to close and killed.
    async fn close_running(&self, r: &Running) {
        for t in lock(&r.tasks).drain(..) {
            t.abort();
        }
        let pages: Vec<Arc<Headless>> = lock(&self.tabs)
            .values()
            .filter_map(|t| t.headless.clone())
            .filter(|h| h.chrome == r.id)
            .collect();
        for h in pages {
            Self::page_gone(&h);
        }
        r.chrome.shutdown().await;
    }

    /// The headless Chrome, started if it isn't running (or was started with another proxy).
    async fn chrome(&self) -> Result<Arc<Running>, BrowserError> {
        let _g = self.chrome_lock.lock().await;
        let proxy = self.proxy();
        let now = lock(&self.running).clone();
        if let Some(r) = &now
            && r.chrome.cdp.status().is_none()
            && r.proxy == proxy
        {
            return Ok(r.clone());
        }
        if let Some(r) = now {
            self.close_running(&r).await;
        }
        let executable = self.install.executable().await?;
        let _ = std::fs::create_dir_all(&self.profile_dir);
        let started = ChromeProcess::start(&ChromeLaunch {
            executable,
            profile_dir: self.profile_dir.clone(),
            sandbox: self.sandbox,
            proxy: proxy.clone(),
        });
        if let Err(e) = started
            .cdp
            .send(
                "Browser.getVersion",
                json!({}),
                None,
                Duration::from_secs(20),
            )
            .await
        {
            started.shutdown().await;
            let said = last_said(&started.stderr());
            let sandbox = if said.to_lowercase().contains("sandbox") {
                " Chrome's sandbox can't start here: set HUNTAWAY_CHROME_SANDBOX=0 in the server's environment."
            } else {
                ""
            };
            let said = if said.is_empty() {
                String::new()
            } else {
                format!(" ({said})")
            };
            return Err(BrowserError::Unavailable(format!(
                "The headless browser didn't start: {}{said}.{sandbox}",
                e.reason()
            )));
        }
        let r = Arc::new(Running {
            id: self.chrome_ids.fetch_add(1, Ordering::Relaxed) + 1,
            chrome: started,
            proxy,
            tasks: Mutex::default(),
        });
        *lock(&self.running) = Some(r.clone());
        // A task's page that opens a window (a `target="_blank"` link, `window.open`) gets its address instead, as the
        // desktop pane does: the window would otherwise run unseen until Chrome closes.
        let me = self.me.clone();
        let rr = r.clone();
        let popups = tokio::spawn(async move {
            let sub = rr.chrome.cdp.subscribe();
            let _ = rr
                .chrome
                .cdp
                .send(
                    "Target.setDiscoverTargets",
                    json!({"discover": true}),
                    None,
                    page::LOAD_TIMEOUT,
                )
                .await;
            popups(me, rr, sub).await;
        });
        lock(&r.tasks).push(popups.abort_handle());
        Ok(r)
    }

    /// Whether a headless page is still there (Chrome may have exited, or the page closed), in a Chrome with the host's
    /// SOCKS proxy now.
    fn alive(&self, h: &Headless) -> bool {
        let r = lock(&self.running).clone();
        match r {
            Some(r) => {
                r.id == h.chrome
                    && r.proxy == self.proxy()
                    && r.chrome.cdp.status().is_none()
                    && !h.gone.fired()
            }
            None => false,
        }
    }

    /// Keep `info` up to date from `page`'s events; a headless page's dialogs are accepted, and remembered. Gives the
    /// tracking's task.
    async fn track(
        &self,
        task: &str,
        page: &CdpPage,
        info: Arc<watch::Sender<BrowserPage>>,
        headless: bool,
    ) -> AbortHandle {
        let mut sub = page.subscribe();
        let tree = page
            .send("Page.getFrameTree", json!({}))
            .await
            .unwrap_or_default();
        let main_frame = record(&tree, "frameTree")
            .and_then(|t| record(t, "frame"))
            .map_or(String::new(), |f| str_of(f, "id").to_owned());
        let me = self.me.clone();
        let (task_id, p, inf) = (task.to_owned(), page.clone(), info.clone());
        let tracking = tokio::spawn(async move {
            while let Some(e) = sub.recv().await {
                if e.session_id != p.session {
                    continue;
                }
                let Some(me) = me.upgrade() else {
                    return;
                };
                let frame_id = str_of(&e.params, "frameId");
                match e.method.as_str() {
                    "Page.frameNavigated" => {
                        let Some(frame) = record(&e.params, "frame") else {
                            continue;
                        };
                        if frame.contains_key("parentId") {
                            continue;
                        }
                        // Chrome's error page for one that didn't load names the address that didn't in
                        // `unreachableUrl`.
                        let failed = str_of(frame, "unreachableUrl");
                        let to = if failed.is_empty() {
                            format!("{}{}", str_of(frame, "url"), str_of(frame, "urlFragment"))
                        } else {
                            failed.to_owned()
                        };
                        if kept_address(&to) {
                            inf.send_if_modified(|i| {
                                let changed = i.url != to;
                                i.url = to;
                                changed
                            });
                        }
                        // A new page: a dialog of the last one isn't news any more.
                        me.set_tab(&task_id, |t| t.dialog = None);
                    }
                    "Page.navigatedWithinDocument" if frame_id == main_frame => {
                        let url = str_of(&e.params, "url").to_owned();
                        if kept_address(&url) {
                            inf.send_if_modified(|i| {
                                let changed = i.url != url;
                                i.url = url;
                                changed
                            });
                        }
                        refresh(&p, &inf).await;
                    }
                    "Page.frameStartedLoading" if frame_id == main_frame => {
                        inf.send_if_modified(|i| !std::mem::replace(&mut i.loading, true));
                    }
                    "Page.frameStoppedLoading" if frame_id == main_frame => {
                        inf.send_if_modified(|i| std::mem::replace(&mut i.loading, false));
                        refresh(&p, &inf).await;
                    }
                    "Page.domContentEventFired" => refresh(&p, &inf).await,
                    "Page.javascriptDialogOpening" if headless => {
                        let said: String = format!(
                            "{}: {}",
                            str_of(&e.params, "type"),
                            str_of(&e.params, "message")
                        )
                        .chars()
                        .take(500)
                        .collect();
                        me.set_tab(&task_id, |t| t.dialog = Some(said));
                        let _ = p
                            .send("Page.handleJavaScriptDialog", json!({"accept": true}))
                            .await;
                    }
                    _ => {}
                }
            }
        });
        refresh(page, &info).await;
        tracking.abort_handle()
    }

    /// A fresh headless page for `task`.
    async fn open_headless(&self, task: &str, tab: &Tab) -> Result<Arc<Headless>, BrowserError> {
        let r = self.chrome().await?;
        let cdp = &r.chrome.cdp;
        let made = cdp
            .send(
                "Target.createTarget",
                json!({"url": BLANK, "newWindow": true}),
                None,
                super::cdp::SEND_TIMEOUT,
            )
            .await?;
        let target_id = str_of(&made, "targetId").to_owned();
        let attached = cdp
            .send(
                "Target.attachToTarget",
                json!({"targetId": target_id, "flatten": true}),
                None,
                super::cdp::SEND_TIMEOUT,
            )
            .await?;
        let page = CdpPage::of(cdp, Some(str_of(&attached, "sessionId").to_owned()));
        prepare_page(&page).await?;
        let size = *tab.size.borrow();
        set_size(&page, size).await;
        let tracking = self.track(task, &page, tab.info.clone(), true).await;
        let h = Arc::new(Headless {
            chrome: r.id,
            target_id,
            page,
            tasks: Mutex::new(vec![tracking]),
            gone: Signal::default(),
        });
        self.set_tab(task, |t| t.headless = Some(h.clone()));
        Ok(h)
    }

    /// Close a headless page: its tracking, its target, its viewers.
    async fn close_page(h: &Headless) {
        Self::page_gone(h);
        let _ = h
            .page
            .cdp
            .send(
                "Target.closeTarget",
                json!({"targetId": h.target_id}),
                None,
                super::cdp::SEND_TIMEOUT,
            )
            .await;
    }

    /// The task's headless page (opened if it hasn't one), and the address to load into a fresh one.
    async fn headless_of(
        &self,
        task: &str,
        url: Option<&str>,
    ) -> Result<(Arc<Headless>, Option<String>), BrowserError> {
        let _g = self.lock.lock().await;
        let tab = self.tab_of(task);
        if let Some(h) = &tab.headless {
            if self.alive(h) {
                return Ok((h.clone(), None));
            }
            Self::close_page(h).await;
        }
        let was = tab.info.borrow().url.clone();
        let h = self.open_headless(task, &tab).await?;
        // The tab's last address (only a web page's is ever kept), else the one asked for (checked by the caller).
        let load = if was != BLANK && kept_address(&was) {
            Some(was)
        } else {
            url.filter(|u| !u.is_empty()).map(str::to_owned)
        };
        Ok((h, load))
    }

    /// The task's page, opened headless (at its last address, else `url`) if it has none.
    pub async fn page(&self, task: &str, url: Option<&str>) -> Result<TaskPage, BrowserError> {
        self.task_exists(task)?;
        self.touch(task);
        if let Some(p) = self.get_tab(task).and_then(|t| t.desktop) {
            return Ok(TaskPage {
                page: p.page.clone(),
                backend: BrowserBackend::Desktop,
            });
        }
        let (h, load) = self.headless_of(task, url).await?;
        self.touch(task);
        if let Some(load) = load {
            match navigate(&h.page, &load).await {
                Ok(()) | Err(BrowserError::Refused(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(TaskPage {
            page: h.page.clone(),
            backend: BrowserBackend::Headless,
        })
    }

    /// The task's browser now, if it has one open.
    pub fn state(&self, task: &str) -> Option<BrowserState> {
        let t = self.get_tab(task)?;
        if t.desktop.is_none() && t.headless.is_none() {
            return None;
        }
        let p = t.info.borrow().clone();
        let desktop = t.desktop.is_some();
        Some(BrowserState {
            url: p.url,
            title: p.title,
            loading: p.loading,
            backend: if desktop {
                BrowserBackend::Desktop
            } else {
                BrowserBackend::Headless
            },
            watching: t.viewers + i64::from(desktop),
            dialog: t.dialog,
        })
    }

    /// Close the task's headless page (a desktop pane is the app's to close).
    pub async fn close(&self, task: &str) {
        let _g = self.lock.lock().await;
        let mut taken = None;
        self.set_tab(task, |t| {
            taken = t.headless.take();
            t.dialog = None;
        });
        if let Some(h) = taken {
            Self::close_page(&h).await;
        }
    }

    /// The dialog the task's headless page showed since this was last asked, once.
    pub fn take_dialog(&self, task: &str) -> Option<String> {
        lock(&self.tabs).get_mut(task).and_then(|t| t.dialog.take())
    }

    /// How many pages the headless Chrome has open (none when it isn't running): the tasks' pages, and nothing else.
    pub async fn open_pages(&self) -> usize {
        let Some(r) = lock(&self.running).clone() else {
            return 0;
        };
        let got = r
            .chrome
            .cdp
            .send(
                "Target.getTargets",
                json!({}),
                None,
                super::cdp::SEND_TIMEOUT,
            )
            .await
            .unwrap_or_default();
        got.get("targetInfos")
            .and_then(Value::as_array)
            .map_or(0, |infos| {
                infos
                    .iter()
                    .filter_map(Value::as_object)
                    // Chrome's own first page (about:blank, from its command line) isn't a task's.
                    .filter(|t| str_of(t, "type") == "page" && str_of(t, "url") != BLANK)
                    .count()
            })
    }

    /// Close the headless pages nobody has used or watched for 30 minutes, and Chrome when none is left.
    pub async fn reap(&self) {
        // No Chrome, no page to close.
        if lock(&self.running).is_none() {
            return;
        }
        let idle: Vec<String> = lock(&self.tabs)
            .iter()
            .filter(|(_, t)| t.headless.is_some() && t.viewers == 0 && t.used_at.elapsed() > IDLE)
            .map(|(k, _)| k.clone())
            .collect();
        for task in idle {
            self.close(&task).await;
        }
        // Decided under `lock`, which a page being opened holds until it's in `tabs` (Chrome's download and start
        // included), so a Chrome just started for a page is never taken for an idle one.
        let _g = self.lock.lock().await;
        let _c = self.chrome_lock.lock().await;
        if lock(&self.tabs).values().any(|t| t.headless.is_some())
            || self.scratches.load(Ordering::SeqCst) > 0
        {
            return;
        }
        let r = lock(&self.running).take();
        if let Some(r) = r {
            self.close_running(&r).await;
        }
    }

    /// The reaper: every minute, until the handle is aborted.
    pub fn spawn_reaper(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(REAP_EVERY).await;
                let Some(me) = me.upgrade() else { return };
                me.reap().await;
            }
        })
    }

    /// A Chrome started with another SOCKS proxy than the host's now closes: its pages open again in one with this one.
    pub async fn follow_proxy(&self) {
        let _g = self.lock.lock().await;
        let _c = self.chrome_lock.lock().await;
        let r = lock(&self.running).clone();
        let Some(r) = r else { return };
        if r.proxy == self.proxy() {
            return;
        }
        lock(&self.running).take();
        self.close_running(&r).await;
    }

    /// Follows the host's settings: each `settings_changed` looks at the proxy again (`followProxy`).
    /// Subscribed before the first look, so no change falls between; again (and another look) if it falls behind.
    pub fn spawn_proxy_follower(
        self: &Arc<Self>,
        events: Arc<Events>,
    ) -> tokio::task::JoinHandle<()> {
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let mut watch = events.watch(None);
                let Some(browsers) = me.upgrade() else { return };
                browsers.follow_proxy().await;
                drop(browsers);
                while let Some(e) = watch.live.recv().await {
                    if e.kind() != "settings_changed" {
                        continue;
                    }
                    let Some(browsers) = me.upgrade() else { return };
                    browsers.follow_proxy().await;
                }
            }
        })
    }

    /// `use` on a page of its own in the headless Chrome (started if it isn't running), which nobody sees and which
    /// closes after: `html_preview`'s. Chrome stays up while one is open.
    pub async fn scratch<T, F, Fut>(&self, f: F) -> Result<T, BrowserError>
    where
        F: FnOnce(CdpPage) -> Fut,
        Fut: Future<Output = Result<T, BrowserError>>,
    {
        let r = {
            // Under `lock`, as a task's page opens: `reap` doesn't close the Chrome it's opened in.
            let _g = self.lock.lock().await;
            let r = self.chrome().await?;
            self.scratches.fetch_add(1, Ordering::SeqCst);
            r
        };
        let out = async {
            let cdp = &r.chrome.cdp;
            let made = cdp
                .send(
                    "Target.createTarget",
                    json!({"url": BLANK, "newWindow": true}),
                    None,
                    super::cdp::SEND_TIMEOUT,
                )
                .await?;
            let target_id = str_of(&made, "targetId").to_owned();
            let used = async {
                let attached = cdp
                    .send(
                        "Target.attachToTarget",
                        json!({"targetId": target_id, "flatten": true}),
                        None,
                        super::cdp::SEND_TIMEOUT,
                    )
                    .await?;
                let page = CdpPage::of(cdp, Some(str_of(&attached, "sessionId").to_owned()));
                prepare_page(&page).await?;
                f(page).await
            }
            .await;
            let _ = cdp
                .send(
                    "Target.closeTarget",
                    json!({"targetId": target_id}),
                    None,
                    super::cdp::SEND_TIMEOUT,
                )
                .await;
            used
        }
        .await;
        self.scratches.fetch_sub(1, Ordering::SeqCst);
        out
    }

    /// A ticket for the task's browser's socket (single use, for a minute). A viewer's size and start address may
    /// come with it (`browser.open`), for a socket relayed from another host, which carries no query: they win over
    /// the socket's.
    pub fn ticket(
        &self,
        task: &str,
        role: BrowserRole,
        start: ViewStart,
    ) -> Result<String, BrowserError> {
        self.task_exists(task)?;
        let mut bytes = [0u8; 24];
        getrandom::fill(&mut bytes).map_err(|e| BrowserError::Cdp(e.to_string()))?;
        let ticket: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let now = Instant::now();
        let mut tickets = lock(&self.tickets);
        tickets.retain(|_, t| t.expires > now);
        tickets.insert(
            ticket.clone(),
            Ticket {
                task: task.to_owned(),
                role,
                start,
                expires: now + TICKET_FOR,
            },
        );
        Ok(ticket)
    }

    /// The first half of the socket, before the upgrade: the ticket redeemed (a bad one is answered without one). The
    /// [`Serve`] it gives runs the socket.
    pub fn prepare(self: &Arc<Self>, ticket: &str) -> Result<Serve, BrowserError> {
        let found = lock(&self.tickets).remove(ticket);
        match found {
            Some(t) if t.expires > Instant::now() => Ok(Serve {
                browsers: self.clone(),
                ticket: t,
            }),
            _ => Err(BrowserError::TicketInvalid),
        }
    }

    /// Stop every page and Chrome (the server is stopping): Chrome is asked to close, so its profile is written out.
    pub async fn shutdown(&self) {
        let r = lock(&self.running).take();
        if let Some(r) = r {
            self.close_running(&r).await;
        }
    }

    /// A viewer of the task's headless page, until it goes or the desktop pane takes the tab.
    async fn view(
        &self,
        task: &str,
        from: &mut mpsc::Receiver<Incoming>,
        to: &mpsc::Sender<Outgoing>,
        query: ViewQuery,
    ) {
        let say = |f: BrowserServerFrame| {
            let to = to.clone();
            async move {
                let _ = to.send(frame(&f)).await;
            }
        };
        let tab = self.tab_of(task);
        if tab.desktop.is_some() {
            return say(BrowserServerFrame::Desktop).await;
        }
        // A first page downloads Chrome: the viewer is told how that's going meanwhile.
        let install = self.install.clone();
        let progress_to = to.clone();
        let progress = tokio::spawn(async move {
            loop {
                if let Some(p) = install.installing() {
                    let _ = progress_to
                        .send(frame(&BrowserServerFrame::Installing {
                            phase: p.phase.into(),
                            received: p.received as f64,
                            total: p.total as f64,
                        }))
                        .await;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        // Web pages only: a viewer may not open the host's files (`file:`) or Chrome's own pages.
        let start = query.url.as_deref().and_then(browser_url);
        let got = self.page(task, start.as_deref()).await;
        progress.abort();
        let got = match got {
            Ok(g) => g,
            Err(e) => {
                let message = match e {
                    BrowserError::TaskNotFound(id) => format!("There's no task {id}."),
                    other => other.reason(),
                };
                return say(BrowserServerFrame::Error { message }).await;
            }
        };
        if got.backend == BrowserBackend::Desktop {
            return say(BrowserServerFrame::Desktop).await;
        }
        let now = self.get_tab(task);
        let r = lock(&self.running).clone();
        let (Some(now), Some(r)) = (now, r) else {
            return say(BrowserServerFrame::Error {
                message: "The page has closed.".into(),
            })
            .await;
        };
        let Some(h) = now.headless.clone() else {
            return say(BrowserServerFrame::Error {
                message: "The page has closed.".into(),
            })
            .await;
        };
        self.set_tab(task, |t| t.viewers += 1);
        let me = self.me.clone();
        let touched = task.to_owned();
        let viewer = ViewerTab {
            cdp: r.chrome.cdp.clone(),
            target_id: h.target_id.clone(),
            main: h.page.clone(),
            info: now.info.clone(),
            size: now.size.clone(),
            taken: now.taken.clone(),
            gone: h.gone.clone(),
            touch: Arc::new(move || {
                if let Some(me) = me.upgrade() {
                    me.touch(&touched);
                }
            }),
        };
        relay_viewer(
            viewer,
            from,
            to,
            size_of(query.width as f64, query.height as f64),
        )
        .await;
        self.set_tab(task, |t| t.viewers -= 1);
        self.touch(task);
    }

    /// The desktop app's pane for `task`, driven through the app's relay of its debugger, until the socket closes.
    async fn attach_desktop(
        &self,
        task: &str,
        mut from: mpsc::Receiver<Incoming>,
        to: mpsc::Sender<Outgoing>,
    ) {
        // The pane's messages, with the ones it sent in parts put back together (`paneText`, HE-71).
        let (messages_tx, messages) = mpsc::unbounded_channel::<String>();
        let reading = tokio::spawn(async move {
            let mut join = PaneJoin::new();
            while let Some(m) = from.recv().await {
                let text = match m {
                    Incoming::Text(t) => join.push_text(&t),
                    Incoming::Binary(b) => join.push_binary(&b),
                };
                if let Some(t) = text.filter(|t| !t.is_empty())
                    && messages_tx.send(t).is_err()
                {
                    return;
                }
            }
        });
        let (write, mut writes) = mpsc::unbounded_channel::<String>();
        let writing = tokio::spawn(async move {
            while let Some(m) = writes.recv().await {
                if to.send(Outgoing::Text(m)).await.is_err() {
                    return;
                }
            }
        });
        let cdp = Cdp::new(
            write,
            messages,
            Box::pin(async { "the desktop app's browser pane closed".to_owned() }),
        );
        let pane = Arc::new(Pane {
            id: self.pane_ids.fetch_add(1, Ordering::Relaxed) + 1,
            page: CdpPage::of(&cdp, None),
        });
        let attached = async {
            prepare_page(&pane.page).await.ok()?;
            let its = page_info(&pane.page).await.unwrap_or_default();
            let (tab, was, had_headless) = {
                let _g = self.lock.lock().await;
                let tab = self.tab_of(task);
                let was = tab.info.borrow().url.clone();
                // Viewers of the stream are told the pane has it now, and go.
                tab.taken.fire();
                let mut old = None;
                self.set_tab(task, |t| {
                    t.desktop = Some(pane.clone());
                    old = t.headless.take();
                    t.taken = Signal::default();
                });
                if let Some(h) = &old {
                    Self::close_page(h).await;
                }
                (tab, was, old.is_some())
            };
            let tracking = self.track(task, &pane.page, tab.info.clone(), false).await;
            // The agent's page carries over to the pane.
            if had_headless && was != BLANK && kept_address(&was) && was != its.url {
                let _ = navigate(&pane.page, &was).await;
            }
            self.touch(task);
            Some(tracking)
        }
        .await;
        if attached.is_some() {
            cdp.closed().await;
        }
        if let Some(t) = attached {
            t.abort();
        }
        self.set_tab(task, |t| {
            if t.desktop.as_ref().is_some_and(|d| d.id == pane.id) {
                t.desktop = None;
            }
        });
        cdp.close("the desktop app's browser pane closed");
        reading.abort();
        writing.abort();
    }
}

/// Windows a task's headless page opens: each is closed once it has a web address (straight away, or when it gets
/// one), which then loads in the task's page. One that never gets one (a script's blank window) is closed with Chrome.
async fn popups(me: Weak<Browsers>, r: Arc<Running>, mut sub: super::cdp::Subscription) {
    // The new windows still blank, by their target id: the task's page that opened them.
    let mut waiting: HashMap<String, String> = HashMap::new();
    while let Some(e) = sub.recv().await {
        if e.method == "Target.targetDestroyed" {
            waiting.remove(str_of(&e.params, "targetId"));
            continue;
        }
        let Some(info) = record(&e.params, "targetInfo") else {
            continue;
        };
        if str_of(info, "type") != "page" {
            continue;
        }
        let id = str_of(info, "targetId").to_owned();
        let opener = if e.method == "Target.targetCreated" && !str_of(info, "openerId").is_empty() {
            str_of(info, "openerId").to_owned()
        } else if e.method == "Target.targetInfoChanged"
            && let Some(o) = waiting.get(&id)
        {
            o.clone()
        } else {
            continue;
        };
        let Some(to) = browser_url(str_of(info, "url")) else {
            waiting.insert(id, opener);
            continue;
        };
        waiting.remove(&id);
        let _ = r
            .chrome
            .cdp
            .send(
                "Target.closeTarget",
                json!({"targetId": id}),
                None,
                super::cdp::SEND_TIMEOUT,
            )
            .await;
        let Some(browsers) = me.upgrade() else { return };
        let page = lock(&browsers.tabs)
            .values()
            .filter_map(|t| t.headless.clone())
            .find(|h| h.target_id == opener)
            .map(|h| h.page.clone());
        if let Some(page) = page {
            let going = tokio::spawn(async move {
                let _ = navigate(&page, &to).await;
            });
            lock(&r.tasks).push(going.abort_handle());
        }
    }
}

/// A socket whose ticket was good: [`Serve::run`] runs it as its role says.
pub struct Serve {
    browsers: Arc<Browsers>,
    ticket: Ticket,
}

impl Serve {
    /// The socket (`from` its frames, `to` what is sent; a closed `from` is the socket gone), with its query: a
    /// viewer's stream, or the desktop pane's relay, until it closes.
    pub async fn run(
        self,
        query: ViewQuery,
        mut from: mpsc::Receiver<Incoming>,
        to: mpsc::Sender<Outgoing>,
    ) {
        let task = self.ticket.task.clone();
        if self.ticket.role == BrowserRole::Desktop {
            return self.browsers.attach_desktop(&task, from, to).await;
        }
        let s = &self.ticket.start;
        let query = ViewQuery {
            width: s.width.filter(|w| *w > 0).unwrap_or(query.width),
            height: s.height.filter(|h| *h > 0).unwrap_or(query.height),
            url: s.url.clone().filter(|u| !u.is_empty()).or(query.url),
        };
        self.browsers.view(&task, &mut from, &to, query).await;
    }
}

/// Load an address a viewer typed; fails with why it didn't load.
pub(super) async fn viewer_navigate(page: &CdpPage, url: &str) -> Result<(), String> {
    let Some(to) = browser_url(url) else {
        return Err(format!(
            "{url} isn't a web address: only http: and https: pages open here."
        ));
    };
    navigate(page, &to).await.map_err(|e| e.reason())
}

/// Back, forward, reload, from a viewer.
pub(super) async fn viewer_go(page: &CdpPage, go: Go) -> Result<(), String> {
    page::history(page, go).await.map_err(|e| e.reason())
}
