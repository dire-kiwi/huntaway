//! `/api/browser/{ticket}`: the page live (its frames one way, the mouse and keys the other), or the pane of the user's
//! desktop app that is the task's browser from then on.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use axum::extract::{Path, Query, State as Shared};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::{MissedTickBehavior, interval, sleep_until};

use super::cdp::{Cdp, Done, Page, text};
use super::page::{self, web_address};
use super::{BLANK, DEFAULT_SIZE, Headless, Open, Pane, Size, TICKET, Tab, Ticket, is_kept, open};
use crate::app::App;
use crate::contract::types::{BrowserClientFrame, BrowserClientFrameAction, BrowserClientFrameAction2, BrowserClientFrameGo, BrowserRole, BrowserServerFrame};
use crate::platform::json;
use crate::platform::lock::held;
use crate::platform::text::secs;
use crate::rpc::MAX_MESSAGE;
use crate::tasks::repo;

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Asked {
    width: String,
    height: String,
    url: String,
}

pub async fn socket(Shared(app): Shared<App>, Path(ticket): Path<String>, Query(asked): Query<Asked>, upgrade: crate::http::Upgrade) -> Response {
    let Some(mut ticket) = held(&app.browsers.tickets).remove(&ticket).filter(|t| t.made.elapsed() < TICKET) else {
        return crate::http::json(StatusCode::FORBIDDEN, &json!({"error": "no such browser ticket, or it expired"}));
    };
    let upgrade = match upgrade {
        Ok(upgrade) => upgrade,
        Err(no) => return no.into_response(),
    };
    let side = |own: Option<i64>, asked: &str, or: i64| {
        #[expect(clippy::cast_possible_truncation, reason = "a size, which is kept within bounds after")]
        let asked = || asked.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0).map(|n| n.round() as i64);
        own.filter(|n| *n > 0).or_else(asked).unwrap_or(or)
    };
    let size = Size::of(side(ticket.width, &asked.width, DEFAULT_SIZE.width), side(ticket.height, &asked.height, DEFAULT_SIZE.height));
    ticket.url = ticket.url.take().filter(|u| !u.is_empty()).or(Some(asked.url));
    upgrade.max_message_size(MAX_MESSAGE).max_frame_size(MAX_MESSAGE).on_upgrade(move |socket| async move {
        match ticket.role {
            BrowserRole::Desktop => be_the_browser(&app, &ticket.task, socket).await,
            BrowserRole::View => {
                let (to, from) = socket.split();
                view(&app, &ticket, size, Out(to), from).await;
            }
        }
    })
}

struct Out(SplitSink<WebSocket, Message>);
impl Out {
    async fn say(&mut self, frame: &BrowserServerFrame) {
        let _ = self.0.send(Message::Text(json!(frame).to_string().into())).await;
    }
    async fn error(&mut self, message: String) {
        self.say(&BrowserServerFrame::Error { message }).await;
    }
    async fn page(&mut self, tab: &Tab) {
        let p = tab.info.borrow().clone();
        self.say(&BrowserServerFrame::Page { url: p.url, title: p.title, loading: p.loading }).await;
    }
}

/// Opens the page, saying meanwhile how far the installing of Chrome is.
async fn opened(app: &App, ticket: &Ticket, out: &mut Out) -> Done<Open> {
    if app.read(|t| repo::get(t, &ticket.task)).map_err(|e| e.text())?.is_none() {
        return Err(format!("There's no task {}.", ticket.task));
    }
    let url = ticket.url.as_deref().and_then(web_address);
    let mut opening = std::pin::pin!(open(app, &ticket.task, url.as_deref()));
    let mut each = interval(secs(1));
    loop {
        tokio::select! {
            biased;
            done = &mut opening => return done,
            _ = each.tick() => if let Some((phase, received, total)) = app.browsers.install.installing() {
                #[expect(clippy::cast_precision_loss, reason = "a download is far below where it shows")]
                let (received, total) = (received as f64, total as f64);
                out.say(&BrowserServerFrame::Installing { phase: phase.into(), received, total }).await;
            },
        }
    }
}

/// Counts as someone looking, for as long as it is there.
struct Looking<'a>(&'a Tab);
impl<'a> Looking<'a> {
    fn new(tab: &'a Tab) -> Self {
        held(&tab.now).viewers += 1;
        Self(tab)
    }
}
impl Drop for Looking<'_> {
    fn drop(&mut self) {
        let mut now = held(&self.0.now);
        now.viewers -= 1;
        now.used = Instant::now();
    }
}

/// What comes of the things it starts and doesn't wait for.
enum News {
    Failed(String),
    Shot(Vec<u8>),
}
/// A frame of the page's, and what Chrome knows it by; none for a picture taken.
type Frame = (Vec<u8>, Option<i64>);

struct View {
    tab: Arc<Tab>,
    headless: Arc<Headless>,
    /// The view's own session with the page.
    page: Page,
    out: Out,
    /// The frame the viewer hasn't said it drew.
    in_flight: Option<Option<i64>>,
    /// The latest since, which is all that is kept.
    waiting: Option<Frame>,
    has_sent: bool,
    size: Option<Size>,
    /// When to take a picture, if no frame has come by then: a page that doesn't change gives none.
    shot: Option<Instant>,
    doing: JoinSet<()>,
    tell: mpsc::UnboundedSender<News>,
}

async fn view(app: &App, ticket: &Ticket, size: Size, mut out: Out, mut from: SplitStream<WebSocket>) {
    let tab = app.browsers.tab(&ticket.task);
    let mut taken = tab.taken.subscribe();
    let headless = match opened(app, ticket, &mut out).await {
        Ok(Open::Headless(headless)) => headless,
        Ok(Open::Desktop(_)) => return out.say(&BrowserServerFrame::Desktop).await,
        Err(why) => return out.error(why).await,
    };
    let _looking = Looking::new(&tab);
    let cdp = headless.target.page.cdp.clone();
    let attached = cdp.send("Target.attachToTarget", json!({"targetId": headless.target.id, "flatten": true}), None, secs(30)).await;
    let Ok(attached) = attached else { return out.error("The page has closed.".into()).await };
    let session = text(&attached, "sessionId").to_owned();
    let page = Page { cdp: cdp.clone(), session: Some(session.clone()) };

    let (tell, mut news) = mpsc::unbounded_channel();
    let (mut events, mut info, mut sizes, mut gone) = (page.events(), tab.info.subscribe(), tab.size.subscribe(), headless.gone.subscribe());
    let mut v =
        View { tab: tab.clone(), headless, page, out, in_flight: None, waiting: None, has_sent: false, size: None, shot: None, doing: JoinSet::new(), tell };
    v.out.page(&tab).await;
    v.doing.spawn({
        let (tab, page) = (tab.clone(), v.headless.target.page.clone());
        async move {
            let mut each = interval(secs(2));
            each.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                each.tick().await;
                tab.refresh(&page).await;
            }
        }
    });
    v.page.tell("Page.enable", &json!({}));
    v.resize(size).await;
    loop {
        let shot = v.shot;
        tokio::select! {
            biased;
            _ = taken.changed() => {
                v.out.say(&BrowserServerFrame::Desktop).await;
                break;
            }
            () = async { drop(gone.wait_for(|gone| *gone).await) } => {
                v.closed().await;
                break;
            }
            message = from.next() => match message {
                Some(Ok(Message::Text(text))) => v.take(&text).await,
                Some(Ok(Message::Binary(bytes))) => v.take(&String::from_utf8_lossy(&bytes)).await,
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => break,
            },
            event = events.next() => match event {
                None => {
                    v.closed().await;
                    break;
                }
                Some(e) if e.method == "Page.screencastFrame" => {
                    if let Ok(bytes) = STANDARD.decode(text(&e.params, "data")) {
                        v.frame((bytes, e.params["sessionId"].as_i64())).await;
                    }
                }
                Some(_) => {}
            },
            _ = info.changed() => v.out.page(&tab).await,
            _ = sizes.changed() => {
                let size = *sizes.borrow_and_update();
                v.show(size).await;
            }
            Some(news) = news.recv() => match news {
                News::Failed(why) => v.out.error(why).await,
                News::Shot(bytes) if !v.has_sent => v.frame((bytes, None)).await,
                News::Shot(_) => {}
            },
            () = async { sleep_until(shot.unwrap_or_else(Instant::now).into()).await }, if shot.is_some() => v.take_shot(),
        }
    }
    cdp.tell("Target.detachFromTarget", &json!({"sessionId": session}), None);
}

impl View {
    async fn closed(&mut self) {
        let _ = self.out.0.send(Message::Close(Some(CloseFrame { code: 1012, reason: "the page closed".into() }))).await;
    }

    /// Has Chrome go on: it sends a few frames at most that nobody has said they got.
    fn acknowledge(&self, frame: Option<i64>) {
        if let Some(id) = frame {
            self.page.tell("Page.screencastFrameAck", &json!({"sessionId": id}));
        }
    }
    async fn frame(&mut self, (bytes, id): Frame) {
        if self.in_flight.is_some() {
            if let Some((_, dropped)) = self.waiting.replace((bytes, id)) {
                self.acknowledge(dropped);
            }
            return;
        }
        self.in_flight = Some(id);
        self.has_sent = true;
        let _ = self.out.0.send(Message::Binary(bytes.into())).await;
    }
    async fn drawn(&mut self) {
        if let Some(id) = self.in_flight.take() {
            self.acknowledge(id);
        }
        if let Some(next) = self.waiting.take() {
            self.frame(next).await;
        }
    }

    async fn resize(&mut self, size: Size) {
        size.set(&self.headless.target.page);
        self.tab.size.send_if_modified(|was| std::mem::replace(was, size) != size);
        self.show(size).await;
    }
    async fn show(&mut self, size: Size) {
        if self.size.replace(size) == Some(size) {
            return;
        }
        let Size { width, height } = size;
        self.out.say(&BrowserServerFrame::Viewport { width, height }).await;
        self.page.tell("Page.stopScreencast", &json!({}));
        self.page.tell("Page.startScreencast", &json!({"format": "jpeg", "quality": 70, "maxWidth": width, "maxHeight": height, "everyNthFrame": 1}));
        self.has_sent = false;
        self.shot = Some(Instant::now() + Duration::from_millis(300));
    }
    fn take_shot(&mut self) {
        self.shot = None;
        if self.has_sent {
            return;
        }
        let (page, tell) = (self.page.clone(), self.tell.clone());
        self.doing.spawn(async move {
            let shot = page.send_within("Page.captureScreenshot", json!({"format": "jpeg", "quality": 70}), secs(5)).await;
            if let Some(bytes) = shot.ok().and_then(|s| STANDARD.decode(text(&s, "data")).ok()) {
                let _ = tell.send(News::Shot(bytes));
            }
        });
    }

    /// Goes somewhere, while the view goes on.
    fn go<F: Future<Output = Done<()>> + Send + 'static>(&mut self, going: impl FnOnce(Page) -> F) {
        self.tab.touch();
        let (going, tell) = (going(self.headless.target.page.clone()), self.tell.clone());
        self.doing.spawn(async move {
            if let Err(why) = going.await {
                let _ = tell.send(News::Failed(why));
            }
        });
    }

    async fn take(&mut self, message: &str) {
        let Ok(frame) = json::from_str(message) else { return };
        match frame {
            BrowserClientFrame::Ack => self.drawn().await,
            BrowserClientFrame::Resize { width, height } => self.resize(Size::of(width, height)).await,
            BrowserClientFrame::Mouse { action, x, y, button, buttons, click_count, modifiers } => {
                let kind = match action {
                    BrowserClientFrameAction::Down => "mousePressed",
                    BrowserClientFrameAction::Up => "mouseReleased",
                    BrowserClientFrameAction::Move => "mouseMoved",
                };
                let about = json!({"type": kind, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": click_count, "modifiers": modifiers});
                self.page.tell("Input.dispatchMouseEvent", &about);
            }
            BrowserClientFrame::Wheel { x, y, dx, dy, modifiers } => {
                let about = json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy, "modifiers": modifiers});
                self.page.tell("Input.dispatchMouseEvent", &about);
            }
            BrowserClientFrame::Key { action, key, code, key_code, modifiers, text } => {
                let mut about = json!({"type": "rawKeyDown", "key": key, "code": code, "windowsVirtualKeyCode": key_code, "modifiers": modifiers});
                if action == BrowserClientFrameAction2::Up {
                    about["type"] = "keyUp".into();
                } else if let Some(text) = text.filter(|t| !t.is_empty()) {
                    about["type"] = "keyDown".into();
                    about["text"] = text.as_str().into();
                    about["unmodifiedText"] = text.into();
                }
                self.page.tell("Input.dispatchKeyEvent", &about);
            }
            BrowserClientFrame::Text { text } => self.page.tell("Input.insertText", &json!({"text": text})),
            BrowserClientFrame::Navigate { url } => match web_address(&url) {
                None => self.out.error(format!("{url} isn't a web address: only http: and https: pages open here.")).await,
                Some(to) => self.go(move |page: Page| async move { page::navigate(&page, &to).await }),
            },
            BrowserClientFrame::Go { go: BrowserClientFrameGo::Stop } => self.headless.target.page.tell("Page.stopLoading", &json!({})),
            BrowserClientFrame::Go { go } => self.go(move |page: Page| async move { page::go(&page, go.as_str()).await }),
        }
    }
}

/// Frames of a pane's put together: a big message comes as `{"parts":n}`, then that many pieces.
#[derive(Default)]
struct Pieces {
    left: usize,
    whole: Vec<u8>,
}
const MAX_PIECES: usize = 100;
impl Pieces {
    fn text(&mut self, text: &str) -> Option<String> {
        self.whole.clear();
        let count = text.strip_prefix("{\"parts\":").and_then(|t| t.strip_suffix('}')).filter(|n| n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()));
        self.left = count.and_then(|n| n.parse().ok()).filter(|n| (1..=MAX_PIECES).contains(n)).unwrap_or_default();
        (self.left == 0).then(|| text.to_owned())
    }
    fn bytes(&mut self, bytes: &[u8]) -> Option<String> {
        self.whole.extend_from_slice(bytes);
        self.left = self.left.saturating_sub(1);
        (self.left == 0).then(|| String::from_utf8_lossy(&std::mem::take(&mut self.whole)).into_owned())
    }
}

async fn be_the_browser(app: &App, task: &str, socket: WebSocket) {
    let (mut to, mut from) = socket.split();
    let (write, mut writes) = mpsc::unbounded_channel::<String>();
    let cdp = Cdp::new(write);
    let tab = app.browsers.tab(task);
    let pane = Pane { id: app.browsers.panes.fetch_add(1, Ordering::Relaxed) + 1, page: Page { cdp: cdp.clone(), session: None } };
    let writing = async {
        while let Some(message) = writes.recv().await {
            if to.send(Message::Text(message.into())).await.is_err() {
                break;
            }
        }
    };
    let reading = async {
        let mut pieces = Pieces::default();
        while let Some(Ok(message)) = from.next().await {
            let whole = match message {
                Message::Text(text) => pieces.text(&text),
                Message::Binary(bytes) => pieces.bytes(&bytes),
                Message::Ping(_) | Message::Pong(_) => None,
                Message::Close(_) => break,
            };
            if let Some(whole) = whole {
                cdp.receive(&whole);
            }
        }
        cdp.close("the desktop app's browser pane closed");
    };
    let taking = async {
        if take_over(&tab, &pane).await.is_ok() {
            cdp.closed().await;
        }
    };
    tokio::select! { () = writing => {}, () = reading => {}, () = taking => {} }
    cdp.close("the desktop app's browser pane closed");
    let mut now = held(&tab.now);
    if now.desktop.as_ref().is_some_and(|d| d.id == pane.id) {
        now.desktop = None;
    }
}
/// Makes the pane the task's browser, where the headless one was.
async fn take_over(tab: &Arc<Tab>, pane: &Pane) -> Done<()> {
    page::prepare(&pane.page).await?;
    let (its, _) = page::about(&pane.page).await.unwrap_or_default();
    let was = tab.info.borrow().url.clone();
    let old = {
        let mut now = held(&tab.now);
        now.desktop = Some(pane.clone());
        now.used = Instant::now();
        now.headless.take()
    };
    tab.taken.send_modify(|n| *n += 1);
    if let Some(old) = &old {
        old.end();
    }
    // It ends with the pane, as its events do.
    super::follow(tab, &pane.page, false).await;
    if old.is_some() && was != BLANK && is_kept(&was) && was != its {
        let _ = page::navigate(&pane.page, &was).await;
    }
    tab.touch();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_s_big_messages_come_in_pieces() {
        let mut p = Pieces::default();
        assert_eq!(p.text("{\"id\":1}").as_deref(), Some("{\"id\":1}"));
        assert_eq!(p.text("{\"parts\":2}"), None);
        assert_eq!(p.bytes(b"{\"id\""), None);
        assert_eq!(p.bytes(b":2}").as_deref(), Some("{\"id\":2}"));
        assert_eq!(p.bytes(b"{}").as_deref(), Some("{}"));
        assert_eq!(p.text("{\"parts\":999}").as_deref(), Some("{\"parts\":999}"));
        // What was coming is given up for what comes whole.
        assert_eq!((p.text("{\"parts\":2}"), p.bytes(b"x")), (None, None));
        assert_eq!(p.text("{}").as_deref(), Some("{}"));
        assert_eq!(p.bytes(b"{}").as_deref(), Some("{}"));
    }
}
