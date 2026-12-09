//! The task's browser beside its thread (HE-62; BrowserStream.tsx and BrowserBar.tsx): the host's headless Chrome,
//! streamed. The socket `/api/browser/<ticket>` (a ticket from `browser.open`, one a connection, which also takes the
//! size and the start address, as a hub's relay passes no query on) sends the page as JPEG frames, each drawn and then
//! acknowledged (the next comes after), and JSON frames for the page's address and title, its size, a download of
//! Chrome going, and the desktop app taking the page. The pane's size is the page's (sent a moment after it stops
//! changing); the pointer, wheel, keys and pasted text go back as JSON, in the page's coordinates.
//!
//! The desktop app's own `<webview>` (BrowserWebview.tsx) is [`crate::webview`].

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::UnboundedSender;
use gpui::{
    AnyElement, App, AppContext, Bounds, ClipboardItem, Context, Entity, EntityInputHandler,
    FocusHandle, Focusable, Image, ImageFormat, IntoElement, KeyDownEvent, KeyUpEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, Pixels, Point, Render,
    ScrollDelta, ScrollEvent, Styled, Task, UTF16Selection, Window, div, img, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::route::encode_component;
use huntaway_client::runtime::SocketEvent;
use huntaway_client::storage::Store;
use huntaway_editor::{InputEvent, InputStyle, TextInput};
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::popover::Measured;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use crate::task::model;

#[derive(Debug, Clone, PartialEq)]
enum Conn {
    Connecting,
    Open,
    Installing {
        received: f64,
        total: f64,
        phase: String,
    },
    Desktop,
    Error(String),
    /// The browser couldn't open: not tried again until Retry.
    Failed(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Page {
    url: String,
    title: String,
    loading: bool,
}

/// CDP's modifier bits: Alt 1, Control 2, Meta 4, Shift 8.
fn modifier_bits(m: &gpui::Modifiers) -> u8 {
    m.alt as u8 | (m.control as u8) << 1 | (m.platform as u8) << 2 | (m.shift as u8) << 3
}

/// The DOM's `key`, `code` and `keyCode` of a GPUI key (gpui_web keeps only the key).
fn dom_key(key: &str, key_char: Option<&str>) -> (String, String, u32) {
    let named = |k: &str, code: &str, n: u32| (k.to_owned(), code.to_owned(), n);
    match key {
        "enter" => named("Enter", "Enter", 13),
        "backspace" => named("Backspace", "Backspace", 8),
        "tab" => named("Tab", "Tab", 9),
        "escape" => named("Escape", "Escape", 27),
        "delete" => named("Delete", "Delete", 46),
        "insert" => named("Insert", "Insert", 45),
        "space" => named(" ", "Space", 32),
        "left" => named("ArrowLeft", "ArrowLeft", 37),
        "up" => named("ArrowUp", "ArrowUp", 38),
        "right" => named("ArrowRight", "ArrowRight", 39),
        "down" => named("ArrowDown", "ArrowDown", 40),
        "home" => named("Home", "Home", 36),
        "end" => named("End", "End", 35),
        "pageup" => named("PageUp", "PageUp", 33),
        "pagedown" => named("PageDown", "PageDown", 34),
        _ if key.len() > 1 && key.starts_with('f') && key[1..].parse::<u32>().is_ok() => {
            let n: u32 = key[1..].parse().unwrap_or(1);
            (format!("F{n}"), format!("F{n}"), 111 + n)
        }
        _ => {
            let shown = key_char
                .map(str::to_owned)
                .unwrap_or_else(|| key.to_owned());
            let c = key.chars().next().unwrap_or(' ');
            let (code, n) = if c.is_ascii_alphabetic() {
                (
                    format!("Key{}", c.to_ascii_uppercase()),
                    c.to_ascii_uppercase() as u32,
                )
            } else if c.is_ascii_digit() {
                (format!("Digit{c}"), c as u32)
            } else {
                (String::new(), 0)
            };
            (shown, code, n)
        }
    }
}

/// What a pane's close button does.
pub type OnClose = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

pub struct BrowserStream {
    client: Client,
    store: Option<Store>,
    host: String,
    task_id: String,
    preview: Option<String>,
    on_close: OnClose,
    conn: Conn,
    page: Page,
    failure: Option<String>,
    frame: Option<Arc<Image>>,
    /// A frame drawn and not acknowledged yet.
    to_ack: bool,
    viewport: (f64, f64),
    /// The frame's pixel size.
    frame_size: (f32, f32),
    send: Option<UnboundedSender<String>>,
    /// The frame's box, as last drawn.
    area: Measured,
    /// The size last told to the page.
    told: Option<(i64, i64)>,
    retries: u32,
    shown: bool,
    done: bool,
    address: Entity<TextInput>,
    editing: bool,
    bad: bool,
    focus: FocusHandle,
    io: Option<Task<()>>,
    resize: Option<Task<()>>,
    _subs: Vec<gpui::Subscription>,
}

impl BrowserStream {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: Client,
        store: Option<Store>,
        host: &str,
        task_id: &str,
        preview: Option<String>,
        on_close: OnClose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let address = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("Address, or a port on localhost")
                .with_label("Address")
                .with_style(address_style(false, true))
        });
        let sub = cx.subscribe_in(
            &address,
            window,
            |b, input, e: &InputEvent, window, cx| match e {
                InputEvent::Changed => {
                    let text = input.read(cx).text();
                    // Typed: the page's address no longer replaces it (its own, put in by the page, doesn't count).
                    if text != b.page.url {
                        b.editing = true;
                        b.bad = false;
                    }
                    let empty = text.is_empty();
                    input.update(cx, |i, cx| {
                        i.set_style(address_style(false, empty), cx);
                    });
                    cx.notify();
                }
                InputEvent::Submit(_) => b.submit(window, cx),
                InputEvent::Escape => {
                    let url = b.page.url.clone();
                    b.bad = false;
                    b.editing = false;
                    input.update(cx, |i, cx| {
                        i.set_text(&url, cx);
                        i.set_style(address_style(false, url.is_empty()), cx);
                    });
                    b.focus.focus(window, cx);
                    cx.notify();
                }
                InputEvent::Focused => input.update(cx, |i, cx| {
                    let len = i.text().len();
                    i.select(
                        huntaway_editor::Selection {
                            anchor: 0,
                            head: len,
                        },
                        cx,
                    )
                }),
                InputEvent::Blurred => b.editing = false,
                _ => {}
            },
        );
        let mut b = Self {
            client,
            store,
            host: host.to_owned(),
            task_id: task_id.to_owned(),
            preview,
            on_close,
            conn: Conn::Connecting,
            page: Page::default(),
            failure: None,
            frame: None,
            to_ack: false,
            viewport: (0., 0.),
            frame_size: (0., 0.),
            send: None,
            area: Measured::default(),
            told: None,
            retries: 0,
            shown: false,
            done: false,
            address,
            editing: false,
            bad: false,
            focus: cx.focus_handle(),
            io: None,
            resize: None,
            _subs: vec![sub],
        };
        // The page's address is empty at first: the field takes the keyboard.
        let field = b.address.focus_handle(cx);
        field.focus(window, cx);
        b.connect_when_sized(window, cx);
        b
    }

    fn saved_key(&self) -> String {
        format!("ia.browser:{}:{}", self.host, self.task_id)
    }

    /// The pane's size, at least 200 by 150.
    fn size(&self) -> Option<(i64, i64)> {
        let b = self.area.get()?;
        Some((
            (f32::from(b.size.width).round() as i64).max(200),
            (f32::from(b.size.height).round() as i64).max(150),
        ))
    }

    /// Connects once the pane has been laid out (its size is the page's).
    fn connect_when_sized(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.size().is_some() {
            self.connect(window, cx);
            return;
        }
        self.io = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let ready = this.update(cx, |b, _| b.size().is_some());
                match ready {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(_) => return,
                }
            }
            let _ = this.update_in(cx, |b, window, cx| b.connect(window, cx));
        }));
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((width, height)) = self.size() else {
            return;
        };
        self.told = Some((width, height));
        let start = self
            .store
            .as_ref()
            .and_then(|s| s.raw(&self.saved_key()))
            .or_else(|| self.preview.clone())
            .unwrap_or_default();
        let (client, host, task) = (self.client.clone(), self.host.clone(), self.task_id.clone());
        let mut payload = json!({ "task_id": task, "width": width, "height": height });
        let mut search = format!("?width={width}&height={height}");
        if !start.is_empty() {
            payload["url"] = Value::String(start.clone());
            search.push_str(&format!("&url={}", encode_component(&start)));
        }
        self.io = Some(cx.spawn_in(window, async move |this, cx| {
            let opened = client.mutate(&host, "browser.open", payload).await;
            let url = match opened {
                Ok(v) => match v.get("ticket").and_then(Value::as_str) {
                    Some(ticket) => {
                        let path = format!("/api/browser/{}", encode_component(ticket));
                        client.host_socket_url(&host, &path, &search).await
                    }
                    None => Err("Can't reach the task's browser".to_owned()),
                },
                Err(e) => Err(model::error_text(&e)
                    .unwrap_or_else(|| "Can't reach the task's browser".into())),
            };
            let socket = match url {
                Ok(u) => client.connect(&u).await,
                Err(e) => Err(e),
            };
            let socket = match socket {
                Ok(s) => s,
                Err(why) => {
                    let _ = this.update_in(cx, |b, window, cx| b.retry(why, window, cx));
                    return;
                }
            };
            let _ = this.update(cx, |b, _| {
                b.shown = false;
                b.send = Some(socket.send.clone());
            });
            let mut events = socket.events;
            while let Some(event) = events.next().await {
                let ok = match event {
                    SocketEvent::Binary(bytes) => {
                        this.update_in(cx, |b, window, cx| b.draw(bytes, window, cx))
                    }
                    SocketEvent::Text(t) => this.update(cx, |b, cx| {
                        if let Ok(v) = huntaway_protocol::json_text::from_str::<Value>(&t) {
                            b.handle(&v, cx);
                        }
                    }),
                    SocketEvent::Closed(_) => break,
                };
                if ok.is_err() {
                    return;
                }
            }
            let _ = this.update_in(cx, |b, window, cx| {
                b.send = None;
                if !b.done {
                    b.retry(
                        "The browser's connection closed: trying again…".into(),
                        window,
                        cx,
                    );
                }
            });
        }));
    }

    fn retry(&mut self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        self.retries += 1;
        self.conn = Conn::Error(why);
        let wait = Duration::from_millis((500u64 << self.retries.min(5)).min(10_000));
        self.io = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update_in(cx, |b, window, cx| b.connect(window, cx));
        }));
        cx.notify();
    }

    /// A frame: drawn, then acknowledged once painted.
    fn draw(&mut self, bytes: Vec<u8>, window: &mut Window, cx: &mut Context<Self>) {
        self.frame_size = jpeg_size(&bytes).unwrap_or(self.frame_size);
        self.frame = Some(Arc::new(Image::from_bytes(ImageFormat::Jpeg, bytes)));
        self.to_ack = true;
        let this = cx.entity().downgrade();
        window.on_next_frame(move |_, cx| {
            let _ = this.update(cx, |b, _| {
                if b.to_ack {
                    b.to_ack = false;
                    b.send_json(json!({ "type": "ack" }));
                }
            });
        });
        cx.notify();
    }

    fn handle(&mut self, v: &Value, cx: &mut Context<Self>) {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let n = |k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.);
        match v.get("type").and_then(Value::as_str) {
            Some("page") => {
                let url = s("url");
                self.page = Page {
                    url: if url == "about:blank" {
                        String::new()
                    } else {
                        url.clone()
                    },
                    title: s("title"),
                    loading: v.get("loading").and_then(Value::as_bool) == Some(true),
                };
                if (url.starts_with("http:") || url.starts_with("https:"))
                    && let Some(store) = &self.store
                {
                    store.set_raw(&self.saved_key(), Some(&url));
                }
                if !self.editing {
                    let shown = self.page.url.clone();
                    self.address.update(cx, |i, cx| {
                        i.set_text(&shown, cx);
                        i.set_style(address_style(self.bad, shown.is_empty()), cx);
                    });
                }
            }
            Some("viewport") => {
                self.viewport = (n("width"), n("height"));
                self.shown = true;
                self.retries = 0;
                self.conn = Conn::Open;
            }
            Some("installing") => {
                self.conn = Conn::Installing {
                    received: n("received"),
                    total: n("total"),
                    phase: s("phase"),
                };
            }
            Some("desktop") => {
                self.done = true;
                self.conn = Conn::Desktop;
            }
            Some("error") => {
                if !self.shown {
                    self.done = true;
                    self.conn = Conn::Failed(s("message"));
                } else {
                    self.failure = Some(s("message"));
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn send_json(&self, v: Value) {
        if let Some(s) = &self.send {
            let _ = s.unbounded_send(v.to_string());
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.address.read(cx).text();
        let to = huntaway_shared::browser_url::browser_url(&text);
        self.bad = to.is_none();
        let empty = text.is_empty();
        let bad = self.bad;
        self.address
            .update(cx, |i, cx| i.set_style(address_style(bad, empty), cx));
        let Some(to) = to else {
            cx.notify();
            return;
        };
        self.editing = false;
        self.failure = None;
        self.focus.focus(window, cx);
        self.send_json(json!({ "type": "navigate", "url": to }));
        cx.notify();
    }

    fn go(&self, to: &str) {
        self.send_json(json!({ "type": "go", "go": to }));
    }

    /// The page's point under `p`: the frame fills its box keeping its shape (`object-contain`).
    fn point_in(&self, p: Point<Pixels>) -> Option<(f64, f64)> {
        let b: Bounds<Pixels> = self.area.get()?;
        let (fw, fh) = self.frame_size;
        if fw == 0. || self.viewport.0 == 0. {
            return None;
        }
        let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
        let scale = (bw / fw).min(bh / fh);
        let x = (f32::from(p.x - b.origin.x) - (bw - fw * scale) / 2.) / scale;
        let y = (f32::from(p.y - b.origin.y) - (bh - fh * scale) / 2.) / scale;
        if x < 0. || y < 0. || x > fw || y > fh {
            return None;
        }
        Some((
            x as f64 * self.viewport.0 / fw as f64,
            y as f64 * self.viewport.1 / fh as f64,
        ))
    }

    fn mouse(
        &self,
        action: &str,
        p: Point<Pixels>,
        button: Option<MouseButton>,
        buttons: u8,
        clicks: usize,
        m: &gpui::Modifiers,
    ) {
        let Some((x, y)) = self.point_in(p) else {
            return;
        };
        let button = match (action, button) {
            ("move", _) | (_, None) => "none",
            (_, Some(MouseButton::Left)) => "left",
            (_, Some(MouseButton::Middle)) => "middle",
            (_, Some(MouseButton::Right)) => "right",
            _ => "none",
        };
        self.send_json(json!({
            "type": "mouse",
            "action": action,
            "x": x,
            "y": y,
            "button": button,
            "buttons": buttons,
            "clickCount": if action == "move" { 0 } else { clicks.max(1) },
            "modifiers": modifier_bits(m),
        }));
    }

    fn key(&self, action: &str, ks: &gpui::Keystroke) {
        let (key, code, key_code) = dom_key(&ks.key, ks.key_char.as_deref());
        let m = &ks.modifiers;
        let typing = key.chars().count() == 1 && !m.control && !m.platform && !m.alt;
        let text = (action == "down")
            .then(|| {
                if typing {
                    Some(key.clone())
                } else if key == "Enter" {
                    Some("\r".into())
                } else {
                    None
                }
            })
            .flatten();
        let mut v = json!({ "type": "key", "action": action, "key": key, "code": code, "keyCode": key_code });
        if let Some(t) = text {
            v["text"] = Value::String(t);
        }
        v["modifiers"] = json!(modifier_bits(m));
        self.send_json(v);
    }

    /// The pane resized: the page takes its size a moment after it stops changing.
    fn resized(&mut self, cx: &mut Context<Self>) {
        let Some(size) = self.size() else { return };
        if self.told == Some(size) || self.send.is_none() {
            return;
        }
        self.told = Some(size);
        self.resize = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |b, _| {
                if let Some((w, h)) = b.size() {
                    b.send_json(json!({ "type": "resize", "width": w, "height": h }));
                }
            });
        }));
    }

    fn bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.conn == Conn::Open;
        let this = cx.entity();
        let loading = self.page.loading;
        let close = self.on_close.clone();
        let b = this.clone();
        let f = this.clone();
        let r = this.clone();
        div()
            .flex()
            .flex_none()
            .h(px(40.))
            .items_center()
            .gap(px(2.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(6.))
            .child(
                IconButton::new("browser-back", Icon::ArrowLeft, 14.)
                    .title("Back")
                    .disabled(!open)
                    .on_click(move |_, _, cx| b.read(cx).go("back")),
            )
            .child(
                IconButton::new("browser-forward", Icon::ArrowRight, 14.)
                    .title("Forward")
                    .disabled(!open)
                    .on_click(move |_, _, cx| f.read(cx).go("forward")),
            )
            .child(
                IconButton::new(
                    "browser-reload",
                    if loading { Icon::X } else { Icon::RotateCw },
                    if loading { 14. } else { 13. },
                )
                .title(if loading { "Stop loading" } else { "Reload" })
                .disabled(!open)
                .on_click(move |_, _, cx| r.read(cx).go(if loading { "stop" } else { "reload" })),
            )
            .child(address_field(&self.address, self.bad, &self.page.title, cx))
            .child(
                IconButton::new("browser-close", Icon::X, 15.)
                    .title("Close the browser")
                    .on_click(move |_, w, cx| close(w, cx)),
            )
            .into_any_element()
    }
}

/// The address field in its place in the bar; hovered, why what's typed isn't an address, else the page's title.
pub(crate) fn address_field(
    address: &Entity<TextInput>,
    bad: bool,
    title: &str,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let title = if bad {
        "Not a web address: only http: and https: pages open here"
    } else {
        title
    };
    let title = (!title.is_empty()).then(|| title.to_owned());
    address.update(cx, |i, cx| {
        i.set_a11y_attr("aria-invalid", Some(if bad { "true" } else { "false" }), cx);
        i.set_a11y_attr("title", title.as_deref(), cx);
    });
    div()
        .id("browser-address")
        .mx(px(4.))
        .min_w_0()
        .flex_1()
        .when_some(title, |d, t| d.tooltip(huntaway_widgets::tooltip::text(t)))
        .child(address.clone())
}

/// The address field: `h-7 rounded-md border bg-panel px-2.5 font-mono text-[12px]`, its placeholder in the sans
/// (drawn in the sans while the field is empty); a red border for an address that isn't one.
pub(crate) fn address_style(bad: bool, empty: bool) -> InputStyle {
    let mut s = InputStyle::field();
    s.font_family = if empty { theme::SANS } else { theme::MONO }.into();
    s.font_size = px(12.);
    s.line_height = px(18.);
    s.height = Some(px(28.));
    s.ring = None;
    if bad {
        s.border = Some(alpha(tw::red_500(), 0.7));
        s.focus_border = s.border;
    }
    s
}

/// A JPEG's width and height, from its start-of-frame marker.
fn jpeg_size(b: &[u8]) -> Option<(f32, f32)> {
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xff {
            return None;
        }
        let marker = b[i + 1];
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            let h = u16::from_be_bytes([b[i + 5], b[i + 6]]);
            let w = u16::from_be_bytes([b[i + 7], b[i + 8]]);
            return Some((w as f32, h as f32));
        }
        i += 2 + len;
    }
    None
}

/// NoPage: what the pane shows with no page yet.
pub(crate) fn no_page(children: Option<AnyElement>) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .p(px(24.))
        .text_center()
        .text_px(13.)
        .line_height(px(19.5))
        .text_color(theme::muted())
        .child(icon(Icon::Globe, 22., theme::faint()))
        .child(children.unwrap_or_else(|| {
            let runs = |parts: &[(bool, &str)]| {
                let text: String = parts.iter().map(|(_, t)| *t).collect();
                let runs = parts
                    .iter()
                    .map(|(mono, t)| gpui::TextRun {
                        len: t.len(),
                        font: gpui::font(if *mono { theme::MONO } else { theme::SANS }),
                        color: if *mono { theme::fg() } else { theme::muted() }.into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    })
                    .collect();
                huntaway_a11y::styled(gpui::StyledText::new(text).with_runs(runs))
            };
            div()
                .child(runs(&[
                    (false, "Type an address above: a port like "),
                    (true, "5173"),
                    (
                        false,
                        " opens localhost on the task's host. The agent uses this browser too.",
                    ),
                ]))
                .into_any_element()
        }))
        .into_any_element()
}

impl Focusable for BrowserStream {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for BrowserStream {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.resized(cx);
        let shown = self.conn == Conn::Open || self.frame.is_some();
        let this = cx.entity();
        let mut area = div().relative().min_h_0().flex_1().bg(white(0.02));
        area = area.child(self.area.measure());
        if let Some(frame) = self.frame.clone().filter(|_| shown) {
            let (d, u, m, s) = (this.clone(), this.clone(), this.clone(), this.clone());
            area = area.child(
                div()
                    .id("browser-frame")
                    .absolute()
                    .inset_0()
                    .track_focus(&self.focus)
                    .on_mouse_down(MouseButton::Left, {
                        let d = d.clone();
                        move |e: &MouseDownEvent, w, cx| {
                            d.update(cx, |b, cx| {
                                b.focus.focus(w, cx);
                                b.mouse(
                                    "down",
                                    e.position,
                                    Some(e.button),
                                    1,
                                    e.click_count,
                                    &e.modifiers,
                                );
                            })
                        }
                    })
                    .on_mouse_down(MouseButton::Right, {
                        let d = d.clone();
                        move |e: &MouseDownEvent, _, cx| {
                            d.read(cx).mouse(
                                "down",
                                e.position,
                                Some(e.button),
                                2,
                                e.click_count,
                                &e.modifiers,
                            )
                        }
                    })
                    .on_mouse_down(MouseButton::Middle, move |e: &MouseDownEvent, _, cx| {
                        d.read(cx).mouse(
                            "down",
                            e.position,
                            Some(e.button),
                            4,
                            e.click_count,
                            &e.modifiers,
                        )
                    })
                    .on_mouse_up(MouseButton::Left, {
                        let u = u.clone();
                        move |e: &MouseUpEvent, _, cx| {
                            u.read(cx).mouse(
                                "up",
                                e.position,
                                Some(e.button),
                                0,
                                e.click_count,
                                &e.modifiers,
                            )
                        }
                    })
                    .on_mouse_up(MouseButton::Right, {
                        let u = u.clone();
                        move |e: &MouseUpEvent, _, cx| {
                            u.read(cx).mouse(
                                "up",
                                e.position,
                                Some(e.button),
                                0,
                                e.click_count,
                                &e.modifiers,
                            )
                        }
                    })
                    .on_mouse_up(MouseButton::Middle, move |e: &MouseUpEvent, _, cx| {
                        u.read(cx).mouse(
                            "up",
                            e.position,
                            Some(e.button),
                            0,
                            e.click_count,
                            &e.modifiers,
                        )
                    })
                    .on_mouse_move(move |e: &MouseMoveEvent, _, cx| {
                        let buttons = match e.pressed_button {
                            Some(MouseButton::Left) => 1,
                            Some(MouseButton::Right) => 2,
                            Some(MouseButton::Middle) => 4,
                            _ => 0,
                        };
                        m.read(cx)
                            .mouse("move", e.position, None, buttons, 0, &e.modifiers)
                    })
                    .on_scroll(move |e: &ScrollEvent, _, cx| {
                        cx.stop_propagation();
                        let b = s.read(cx);
                        let Some((x, y)) = b.point_in(e.position) else {
                            return;
                        };
                        // The DOM's wheel: positive dy scrolls down.
                        let (dx, dy) = match e.delta {
                            ScrollDelta::Pixels(p) => (-f32::from(p.x), -f32::from(p.y)),
                            ScrollDelta::Lines(l) => (-l.x * 40., -l.y * 40.),
                        };
                        b.send_json(json!({
                            "type": "wheel", "x": x, "y": y, "dx": dx, "dy": dy,
                            "modifiers": modifier_bits(&e.modifiers),
                        }));
                    })
                    .on_key_down(cx.listener(|b, e: &KeyDownEvent, _, cx| {
                        let m = &e.keystroke.modifiers;
                        // A paste is the page's: the paste event brings its text.
                        if (m.control || m.platform) && e.keystroke.key == "v" {
                            if !cfg!(target_family = "wasm")
                                && let Some(t) = cx.read_from_clipboard().and_then(|c| c.text())
                            {
                                b.send_json(json!({ "type": "text", "text": t }));
                                cx.stop_propagation();
                            }
                            return;
                        }
                        b.key("down", &e.keystroke);
                        cx.stop_propagation();
                    }))
                    .on_key_up(cx.listener(|b, e: &KeyUpEvent, _, cx| {
                        b.key("up", &e.keystroke);
                        cx.stop_propagation();
                    }))
                    .child(img(frame).size_full().object_fit(ObjectFit::Contain))
                    .child(FrameInput { view: this.clone() }),
            );
        }
        let state = self.conn.clone();
        let no_frame = self.frame.is_none();
        if !shown
            && self.page.url.is_empty()
            && !matches!(
                state,
                Conn::Desktop | Conn::Installing { .. } | Conn::Error(_) | Conn::Failed(_)
            )
        {
            area = area.child(div().absolute().inset_0().child(no_page(None)));
        }
        if state == Conn::Connecting && no_frame {
            area = area.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(12.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .text_px(12.)
                    .text_color(theme::muted())
                    .child(
                        div()
                            .mr(px(6.))
                            .child(huntaway_widgets::loading::spinner(13., theme::muted())),
                    )
                    .child(huntaway_a11y::text("Opening the task's browser…")),
            );
        }
        let message = |text: String, red: bool| {
            div()
                .max_w(px(448.))
                .text_color(if red { tw::red_400() } else { theme::muted() })
                .child(huntaway_a11y::text(text))
                .into_any_element()
        };
        match &state {
            Conn::Installing {
                received,
                total,
                phase,
            } => {
                let mb = if phase == "downloading" && *total > 0. {
                    format!(
                        ", {} of {} MB",
                        (received / 1e6).round(),
                        (total / 1e6).round()
                    )
                } else {
                    String::new()
                };
                area = area.child(div().absolute().inset_0().child(no_page(Some(message(
                    format!(
                        "The host is getting its headless browser for the first time ({phase}{mb})."
                    ),
                    false,
                )))));
            }
            Conn::Desktop => {
                area = area.child(div().absolute().inset_0().child(no_page(Some(message(
                    "This task's browser is open in the desktop app on its host, so it isn't streamed here.".into(),
                    false,
                )))));
            }
            Conn::Failed(why) => {
                let retry = this.clone();
                area = area.child(
                    div().absolute().inset_0().child(no_page(Some(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(12.))
                            .child(message(why.clone(), true))
                            .child(
                                div()
                                    .id("browser-retry")
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(theme::line())
                                    .px(px(12.))
                                    .py(px(4.))
                                    .text_color(theme::fg())
                                    .hover(|s| s.bg(white(0.05)))
                                    .child(huntaway_a11y::text("Retry"))
                                    .on_click(move |_, w, cx| {
                                        retry.update(cx, |b, cx| {
                                            b.done = false;
                                            b.retries = 0;
                                            b.conn = Conn::Connecting;
                                            b.frame = None;
                                            b.connect(w, cx);
                                        })
                                    }),
                            )
                            .into_any_element(),
                    ))),
                );
            }
            Conn::Error(why) if no_frame => {
                area = area.child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(no_page(Some(message(why.clone(), true)))),
                );
            }
            _ => {}
        }
        if let Some(f) = self.failure.clone() {
            let dismiss = this.clone();
            area = area.child(
                div()
                    .absolute()
                    .left(px(12.))
                    .right(px(12.))
                    .bottom(px(12.))
                    // Its Dismiss isn't a click in the page behind it.
                    .occlude()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .rounded(px(4.))
                    .bg(theme::black(0.75))
                    .px(px(8.))
                    .py(px(4.))
                    .text_px(12.)
                    .text_color(tw::red_300())
                    .child(div().min_w_0().flex_1().child(huntaway_a11y::text(f)))
                    .child(
                        div()
                            .id("browser-dismiss")
                            .text_color(theme::muted())
                            .hover(|s| s.text_color(theme::fg()))
                            .child(huntaway_a11y::text("Dismiss"))
                            .on_click(move |_, _, cx| {
                                dismiss.update(cx, |b, cx| {
                                    b.failure = None;
                                    cx.notify();
                                })
                            }),
                    ),
            );
        }
        let _ = window;
        div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(theme::bg())
            .child(self.bar(cx))
            .child(area)
    }
}

/// The frame's text input: what's pasted into the page (on the web, the browser's paste event brings it).
struct FrameInput {
    view: Entity<BrowserStream>,
}

impl IntoElement for FrameInput {
    type Element = gpui::Canvas<()>;
    fn into_element(self) -> Self::Element {
        let view = self.view;
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let focus = view.read(cx).focus.clone();
                window.handle_input(
                    &focus,
                    gpui::ElementInputHandler::new(bounds, view.clone()),
                    cx,
                );
            },
        )
        .absolute()
        .size_full()
    }
}

impl EntityInputHandler for BrowserStream {
    fn text_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }
    fn marked_text_range(
        &self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        None
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}
    fn paste(&mut self, item: ClipboardItem, _: &mut Window, _: &mut Context<Self>) {
        if let Some(text) = item.text().filter(|t| !t.is_empty()) {
            self.send_json(json!({ "type": "text", "text": text }));
        }
    }
    /// Typed text reaches the page as its key events already did.
    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        _: &str,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        _: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
    }
    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        b: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(b)
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_as_the_dom_names_them() {
        assert_eq!(dom_key("enter", None), ("Enter".into(), "Enter".into(), 13));
        assert_eq!(dom_key("a", Some("A")), ("A".into(), "KeyA".into(), 65));
        assert_eq!(dom_key("5", Some("5")), ("5".into(), "Digit5".into(), 53));
        assert_eq!(dom_key("f5", None), ("F5".into(), "F5".into(), 116));
    }
}
