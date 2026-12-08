//! One viewer of a task's headless browser (apps/server/src/browser/viewer.ts), after T3 Code's: a DevTools session
//! of its own on the page, whose screencast (`Page.startScreencast`, JPEG) goes to the viewer as binary frames, one at
//! a time: the next is sent once the viewer says it drew the last (`ack`), and only the newest waits meanwhile, so a
//! slow link never queues stale pictures. Chrome's own acknowledgement of a frame waits for the viewer's too, so it
//! draws no faster than the viewer takes them. The viewer's mouse, keys and text are replayed into the page with
//! `Input.dispatch*`. The frames are the TypeScript's (`BrowserServerFrame`, `BrowserClientFrame`), so either UI
//! watches either host.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use huntaway_protocol::json_text;
use huntaway_protocol::rpc::browser::{
    BrowserClientFrame, BrowserClientFrameGoGo, BrowserClientFrameKeyAction,
    BrowserClientFrameMouseAction, BrowserPage, BrowserServerFrame,
};
use serde_json::json;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::Signal;
use super::cdp::{Cdp, CdpPage, num_of, str_of};
use super::page::Go;
use super::service::{Size, frame, refresh, set_size, size_of, viewer_go, viewer_navigate};
use crate::terminal::{Incoming, Outgoing};

/// What a viewer needs of its tab.
pub struct ViewerTab {
    /// The browser's connection, and the page's target in it.
    pub cdp: Cdp,
    pub target_id: String,
    /// The page's own session (the agent's), on which its size is set and addresses load.
    pub main: CdpPage,
    pub info: Arc<watch::Sender<BrowserPage>>,
    /// The page's size, which any of its viewers may change: each follows it.
    pub size: Arc<watch::Sender<Size>>,
    /// Done once the desktop app's pane takes the tab: the viewer is told, and its socket closes.
    pub taken: Signal,
    /// Done once the page is gone (closed, or Chrome gone): the socket closes, and the viewer connects again.
    pub gone: Signal,
    /// The tab was used now.
    pub touch: Arc<dyn Fn() + Send + Sync>,
}

/// JPEG quality.
const QUALITY: i64 = 70;
/// The "frame id" of a still: no frame of Chrome's.
const STILL: i64 = -1;
/// How long a new screencast is given to send a frame before the viewer gets a still.
const STILL_AFTER: Duration = Duration::from_millis(300);
/// How often a watched page's title is looked at.
const TITLE_EVERY: Duration = Duration::from_secs(2);

/// Chrome's frames: one on the wire, the newest waiting.
#[derive(Default)]
struct Frames {
    /// Chrome's id of the frame on the wire, which the viewer hasn't acknowledged yet.
    in_flight: Option<i64>,
    /// The newest frame that came meanwhile.
    waiting: Option<(Vec<u8>, i64)>,
    /// Whether a frame has gone since the screencast (re)started.
    sent: bool,
}

struct Relay<'a> {
    page: CdpPage,
    to: &'a mpsc::Sender<Outgoing>,
    frames: Frames,
    shown: Option<Size>,
    still_at: Option<Instant>,
}

impl Relay<'_> {
    async fn say(&self, f: BrowserServerFrame) {
        let _ = self.to.send(frame(&f)).await;
    }

    /// A still (`STILL`) is no frame of Chrome's: there's nothing to acknowledge.
    async fn ack_chrome(&self, id: i64) {
        if id != STILL {
            let _ = self
                .page
                .send("Page.screencastFrameAck", json!({"sessionId": id}))
                .await;
        }
    }

    async fn send(&mut self, data: Vec<u8>) {
        self.frames.sent = true;
        let _ = self.to.send(Outgoing::Binary(data)).await;
    }

    async fn on_frame(&mut self, data: Vec<u8>, ack: i64) {
        if self.frames.in_flight.is_none() {
            self.frames.in_flight = Some(ack);
            self.frames.waiting = None;
            return self.send(data).await;
        }
        // The one that was waiting is never sent, but Chrome still waits for its acknowledgement.
        if let Some((_, earlier)) = self.frames.waiting.replace((data, ack)) {
            self.ack_chrome(earlier).await;
        }
    }

    async fn on_ack(&mut self) {
        if let Some(done) = self.frames.in_flight.take() {
            self.ack_chrome(done).await;
        }
        if let Some((data, ack)) = self.frames.waiting.take() {
            self.frames.in_flight = Some(ack);
            self.send(data).await;
        }
    }

    async fn screencast(&self, s: Size) {
        let _ = self.page.send("Page.stopScreencast", json!({})).await;
        let _ = self
            .page
            .send(
                "Page.startScreencast",
                json!({"format": "jpeg", "quality": QUALITY, "maxWidth": s.width, "maxHeight": s.height, "everyNthFrame": 1}),
            )
            .await;
    }

    /// The page's size as this viewer last showed it: a change (its own or another viewer's) is shown once.
    async fn show(&mut self, s: Size) {
        if self.shown == Some(s) {
            return;
        }
        self.shown = Some(s);
        self.say(BrowserServerFrame::Viewport {
            width: s.width,
            height: s.height,
        })
        .await;
        self.screencast(s).await;
        self.frames.sent = false;
        // An idle page draws nothing for a new screencast: the viewer starts from a still unless a frame beats it.
        self.still_at = Some(Instant::now() + STILL_AFTER);
    }
}

fn page_frame(p: &BrowserPage) -> BrowserServerFrame {
    BrowserServerFrame::Page {
        url: p.url.clone(),
        title: p.title.clone(),
        loading: p.loading,
    }
}

fn base64(data: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(data).ok()
}

/// Relay tab `tab` and a viewer's socket until the socket closes, the page goes, or the desktop app takes the tab.
pub async fn relay_viewer(
    tab: ViewerTab,
    from: &mut mpsc::Receiver<Incoming>,
    to: &mpsc::Sender<Outgoing>,
    size: Size,
) {
    // A session of its own, for its screencast; detached when the viewer goes.
    let attached = tab
        .cdp
        .send(
            "Target.attachToTarget",
            json!({"targetId": tab.target_id, "flatten": true}),
            None,
            super::cdp::SEND_TIMEOUT,
        )
        .await;
    let Ok(attached) = attached else {
        let _ = to
            .send(frame(&BrowserServerFrame::Error {
                message: "The page has closed.".into(),
            }))
            .await;
        return;
    };
    let session = str_of(&attached, "sessionId").to_owned();
    let page = CdpPage::of(&tab.cdp, Some(session.clone()));
    let mut sub = tab.cdp.subscribe();
    let mut r = Relay {
        page: page.clone(),
        to,
        frames: Frames::default(),
        shown: None,
        still_at: None,
    };
    // What runs beside the relay: the title's refresh, a viewer's navigation, a still being taken.
    let mut beside: Vec<tokio::task::AbortHandle> = Vec::new();
    let (failures_tx, mut failures) = mpsc::unbounded_channel::<String>();
    let (stills_tx, mut stills) = mpsc::unbounded_channel::<Vec<u8>>();

    // The page's address and title as they change.
    let mut info = tab.info.subscribe();
    let first = page_frame(&info.borrow_and_update());
    r.say(first).await;
    // A script may change the title with no event of the page's: it's looked at while someone watches.
    {
        let (main, inf) = (tab.main.clone(), tab.info.clone());
        beside.push(
            tokio::spawn(async move {
                loop {
                    refresh(&main, &inf).await;
                    tokio::time::sleep(TITLE_EVERY).await;
                }
            })
            .abort_handle(),
        );
    }
    let _ = page.send("Page.enable", json!({})).await;
    let mut sizes = tab.size.subscribe();
    let resized = |w: f64, h: f64| {
        let (main, size) = (tab.main.clone(), tab.size.clone());
        async move {
            let s = size_of(w, h);
            set_size(&main, s).await;
            size.send_replace(s);
        }
    };
    resized(size.width as f64, size.height as f64).await;
    let now = *sizes.borrow_and_update();
    r.show(now).await;

    let closed = tab.cdp.clone();
    let end: Option<Outgoing> = loop {
        let still = r.still_at;
        tokio::select! {
            m = from.recv() => {
                let text = match m {
                    None => break None,
                    Some(Incoming::Text(t)) => t,
                    Some(Incoming::Binary(b)) => String::from_utf8_lossy(&b).into_owned(),
                };
                let Ok(f) = json_text::from_str_shallow::<BrowserClientFrame>(&text) else { continue };
                match f {
                    BrowserClientFrame::Ack => r.on_ack().await,
                    BrowserClientFrame::Resize { width, height } => {
                        resized(width as f64, height as f64).await;
                        let s = *sizes.borrow_and_update();
                        r.show(s).await;
                    }
                    BrowserClientFrame::Mouse { action, x, y, button, buttons, click_count, modifiers } => {
                        let kind = match action {
                            BrowserClientFrameMouseAction::Down => "mousePressed",
                            BrowserClientFrameMouseAction::Up => "mouseReleased",
                            BrowserClientFrameMouseAction::Move => "mouseMoved",
                        };
                        let _ = page.send("Input.dispatchMouseEvent", json!({
                            "type": kind, "x": x, "y": y, "button": button.as_str(), "buttons": buttons,
                            "clickCount": click_count, "modifiers": modifiers,
                        })).await;
                    }
                    BrowserClientFrame::Wheel { x, y, dx, dy, modifiers } => {
                        let _ = page.send("Input.dispatchMouseEvent", json!({
                            "type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy, "modifiers": modifiers,
                        })).await;
                    }
                    BrowserClientFrame::Key { action, key, code, key_code, text, modifiers } => {
                        let params = match (action, text.as_deref()) {
                            (BrowserClientFrameKeyAction::Up, _) => json!({
                                "type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": key_code, "modifiers": modifiers,
                            }),
                            (BrowserClientFrameKeyAction::Down, None | Some("")) => json!({
                                "type": "rawKeyDown", "key": key, "code": code, "windowsVirtualKeyCode": key_code, "modifiers": modifiers,
                            }),
                            (BrowserClientFrameKeyAction::Down, Some(t)) => json!({
                                "type": "keyDown", "key": key, "code": code, "windowsVirtualKeyCode": key_code, "modifiers": modifiers,
                                "text": t, "unmodifiedText": t,
                            }),
                        };
                        let _ = page.send("Input.dispatchKeyEvent", params).await;
                    }
                    BrowserClientFrame::Text { text } => {
                        let _ = page.send("Input.insertText", json!({"text": text})).await;
                    }
                    // Loading a page can take a while: the viewer's input goes on meanwhile.
                    BrowserClientFrame::Navigate { url } => {
                        (tab.touch)();
                        let (main, failed) = (tab.main.clone(), failures_tx.clone());
                        beside.push(tokio::spawn(async move {
                            if let Err(why) = viewer_navigate(&main, &url).await {
                                let _ = failed.send(why);
                            }
                        }).abort_handle());
                    }
                    BrowserClientFrame::Go { go: BrowserClientFrameGoGo::Stop } => {
                        let _ = tab.main.send("Page.stopLoading", json!({})).await;
                    }
                    BrowserClientFrame::Go { go } => {
                        let go = match go {
                            BrowserClientFrameGoGo::Back => Go::Back,
                            BrowserClientFrameGoGo::Forward => Go::Forward,
                            _ => Go::Reload,
                        };
                        (tab.touch)();
                        let (main, failed) = (tab.main.clone(), failures_tx.clone());
                        beside.push(tokio::spawn(async move {
                            if let Err(why) = viewer_go(&main, go).await {
                                let _ = failed.send(why);
                            }
                        }).abort_handle());
                    }
                }
            }
            e = sub.recv() => {
                let Some(e) = e else {
                    // Chrome is gone.
                    break Some(Outgoing::Close(1012, "the page closed".into()));
                };
                if e.session_id.as_deref() != Some(session.as_str()) || e.method != "Page.screencastFrame" {
                    continue;
                }
                if let Some(bytes) = base64(str_of(&e.params, "data")) {
                    let ack = num_of(Some(&e.params), "sessionId", 0.0) as i64;
                    r.on_frame(bytes, ack).await;
                }
            }
            changed = info.changed() => {
                if changed.is_err() { continue; }
                let p = page_frame(&info.borrow_and_update());
                r.say(p).await;
            }
            changed = sizes.changed() => {
                if changed.is_err() { continue; }
                let s = *sizes.borrow_and_update();
                r.show(s).await;
            }
            _ = tab.taken.wait() => {
                r.say(BrowserServerFrame::Desktop).await;
                break None;
            }
            // 1012, "service restart": the viewer asks for a new ticket, which opens the task's page again where it was.
            // The pane taking the tab closes the headless page just after: when both are ready the viewer is told it
            // was taken (select! picks either; the TS's race has `taken` first).
            _ = tab.gone.wait() => {
                if tab.taken.fired() {
                    r.say(BrowserServerFrame::Desktop).await;
                    break None;
                }
                break Some(Outgoing::Close(1012, "the page closed".into()));
            }
            _ = closed.closed() => break Some(Outgoing::Close(1012, "the page closed".into())),
            _ = async { tokio::time::sleep_until(still.unwrap_or_else(Instant::now)).await }, if still.is_some() => {
                r.still_at = None;
                if !r.frames.sent {
                    let (p, stills) = (page.clone(), stills_tx.clone());
                    beside.push(tokio::spawn(async move {
                        let shot = p.send_within(
                            "Page.captureScreenshot",
                            json!({"format": "jpeg", "quality": QUALITY}),
                            Duration::from_secs(5),
                        ).await;
                        if let Some(bytes) = shot.ok().and_then(|s| base64(str_of(&s, "data"))) {
                            let _ = stills.send(bytes);
                        }
                    }).abort_handle());
                }
            }
            Some(bytes) = stills.recv() => {
                if !r.frames.sent {
                    r.on_frame(bytes, STILL).await;
                }
            }
            Some(why) = failures.recv() => r.say(BrowserServerFrame::Error { message: why }).await,
        }
    };
    for b in beside {
        b.abort();
    }
    if let Some(close) = end {
        let _ = to.send(close).await;
    }
    let _ = tab
        .cdp
        .send(
            "Target.detachFromTarget",
            json!({"sessionId": session}),
            None,
            Duration::from_secs(5),
        )
        .await;
}
