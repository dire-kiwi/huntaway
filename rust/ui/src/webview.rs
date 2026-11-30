//! The task's browser in the desktop app (HE-62; BrowserWebview.tsx): for a task on the app's own host, the app's
//! `<webview>`, which it hands to the server to drive for the agent. The page's side is the platform's [`PaneHost`]
//! (rust/web's `panes`): the webview in a layer over the canvas, its events, and the preload's `paneDebugger`, which
//! takes the webview's debugger. Once it's attached, the socket `/api/browser/<ticket>` (a ticket from `browser.pane`,
//! role `desktop`) brings the server's DevTools protocol commands, which go to the debugger, and takes back its
//! answers and events; while it is, the agent's browser tools act on this page. Closed, the pane is kept for the task,
//! off-screen and hidden from the page's readers, so its page stays and still draws for the agent.
//!
//! Where there's no `paneDebugger` (a plain browser, or the app on another machine's server) the browser is streamed
//! ([`crate::browser::BrowserStream`]).

use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, Focusable, IntoElement, ParentElement,
    Pixels, Render, Styled, Task, Window, canvas, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::Client;
use huntaway_client::query::{Query, QueryOptions, QueryState};
use huntaway_client::route::encode_component;
use huntaway_client::storage::Store;
use huntaway_editor::{InputEvent, TextInput};
use huntaway_widgets::Icon;
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw, white};
use serde_json::{Value, json};

use crate::browser::{OnClose, address_style, no_page};

/// What a pane's page and its debugger said.
#[derive(Clone, Debug, PartialEq)]
pub enum PaneEvent {
    /// `did-start-loading` (true) and `did-stop-loading`.
    Loading(bool),
    /// `did-navigate`, `did-navigate-in-page` of the main frame.
    Navigated(String),
    /// `page-title-updated`.
    Title(String),
    /// Whether it can go back and forward.
    Nav { back: bool, forward: bool },
    /// `did-fail-load` of the main frame, other than a navigation another replaced.
    Failed(String),
    /// The debugger took the webview (after `dom-ready`): the server can be given it.
    Attached,
    /// The agent's connection to the page: on, or why not.
    Relay { on: bool, problem: Option<String> },
    /// The connection to the server closed.
    RelayClosed,
}

/// The platform's side: rust/web's webviews and the desktop app's bridge.
pub trait PaneHost {
    /// Whether the desktop app's preload gives the pane's debugger (`huntawayDesktop.paneDebugger`).
    fn bridge(&self) -> bool;
    /// A new pane, whose events go to `events`.
    fn open(&self, events: UnboundedSender<PaneEvent>) -> u64;
    /// Pane `id` shows `src`: its webview is made the first time (once the app has the proxy), later pages are loaded
    /// into it.
    fn load(&self, id: u64, src: &str);
    /// Where pane `id` is (its bounds, and the part of them that shows), or None: kept off-screen at a page's size and
    /// hidden from readers. `invisible` hides its page where it is (an error is shown over it).
    fn place(&self, id: u64, at: Option<(Bounds<Pixels>, Bounds<Pixels>)>, invisible: bool);
    /// `back`, `forward`, `reload`, `stop` or `devtools`.
    fn command(&self, id: u64, command: &str);
    /// Connects pane `id`'s debugger to the server's socket at `url`.
    fn relay(&self, id: u64, url: &str);
    /// The pages' SOCKS proxy (HE-67), given to the app before the first page loads and whenever it changes.
    fn proxy(&self, proxy: Option<&str>);
    /// Takes pane `id` out of the page.
    fn close(&self, id: u64);
}

struct Host(Rc<dyn PaneHost>);

impl gpui::Global for Host {}

/// Sets the platform's pane host (the web build's, at start).
pub fn set_host(cx: &mut App, host: Rc<dyn PaneHost>) {
    cx.set_global(Host(host));
}

fn host(cx: &App) -> Option<Rc<dyn PaneHost>> {
    cx.try_global::<Host>().map(|h| h.0.clone())
}

/// Whether a task on `host_id` gets the desktop app's own browser (`paneDebugger() !== null && host is local`).
pub fn local(cx: &App, client: &Client, host_id: &str) -> bool {
    host(cx).is_some_and(|h| h.bridge()) && client.local_host_id().get().as_deref() == Some(host_id)
}

/// A web page's address: the only kind the pane starts from.
fn is_web(url: &str) -> bool {
    url.starts_with("http:") || url.starts_with("https:")
}

/// How long until the relay is tried again after `retries` failures.
fn backoff(retries: u32) -> Duration {
    Duration::from_millis((500u64 << retries.min(5)).min(10_000))
}

pub struct BrowserWebview {
    client: Client,
    store: Option<Store>,
    host_id: String,
    task_id: String,
    on_close: OnClose,
    pane: Option<(Rc<dyn PaneHost>, u64)>,
    /// Where it started: the first web address it learnt of (later pages are loaded into the webview).
    src: String,
    /// Where it went since.
    went: String,
    title: String,
    loading: bool,
    back: bool,
    forward: bool,
    error: Option<String>,
    relay_on: bool,
    relay_problem: Option<String>,
    attached: bool,
    retries: u32,
    proxy: Option<Option<String>>,
    /// The page the agent has open headless, looked for every 2 seconds while the pane has none.
    status: Option<Query>,
    address: Entity<TextInput>,
    editing: bool,
    bad: bool,
    shown: bool,
    _events: Task<()>,
    _status: Option<Task<()>>,
    retry: Option<Task<()>>,
    _subs: Vec<gpui::Subscription>,
}

impl BrowserWebview {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: Client,
        store: Option<Store>,
        host_id: &str,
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
                    if text != b.url() {
                        b.editing = true;
                        b.bad = false;
                    }
                    let empty = text.is_empty();
                    input.update(cx, |i, cx| i.set_style(address_style(false, empty), cx));
                    cx.notify();
                }
                InputEvent::Submit(_) => b.submit(window, cx),
                InputEvent::Escape => {
                    b.bad = false;
                    b.editing = false;
                    b.show_url(cx);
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
        let (tx, mut rx) = unbounded();
        let pane = host(cx).map(|h| {
            let id = h.open(tx);
            (h, id)
        });
        let events = cx.spawn_in(window, async move |this, cx| {
            while let Some(e) = rx.next().await {
                if this
                    .update_in(cx, |b, window, cx| b.event(e, window, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        let saved = store
            .as_ref()
            .and_then(|s| s.raw(&saved_key(host_id, task_id)));
        let known = [saved.unwrap_or_default(), preview.unwrap_or_default()]
            .into_iter()
            .find(|u| is_web(u))
            .unwrap_or_default();
        let mut b = Self {
            client,
            store,
            host_id: host_id.to_owned(),
            task_id: task_id.to_owned(),
            on_close,
            pane,
            src: String::new(),
            went: String::new(),
            title: String::new(),
            loading: false,
            back: false,
            forward: false,
            error: None,
            relay_on: false,
            relay_problem: None,
            attached: false,
            retries: 0,
            proxy: None,
            status: None,
            address,
            editing: false,
            bad: false,
            shown: true,
            _events: events,
            _status: None,
            retry: None,
            _subs: vec![sub],
        };
        if known.is_empty() {
            b.watch_status(window, cx);
            // The address is empty at first: the field takes the keyboard.
            let field = b.address.focus_handle(cx);
            field.focus(window, cx);
        } else {
            b.start(known, cx);
        }
        b
    }

    fn url(&self) -> String {
        if self.went.is_empty() {
            self.src.clone()
        } else {
            self.went.clone()
        }
    }

    /// The address bar shows the page's address unless the user has typed in it.
    fn show_url(&mut self, cx: &mut Context<Self>) {
        if self.editing {
            return;
        }
        let (url, bad) = (self.url(), self.bad);
        self.address.update(cx, |i, cx| {
            i.set_text(&url, cx);
            i.set_style(address_style(bad, url.is_empty()), cx);
        });
    }

    /// The agent's page, looked for while the pane has none.
    fn watch_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let q = self.client.query(
            &self.host_id,
            "browser.status",
            json!({ "task_id": self.task_id }),
            QueryOptions {
                refresh: Some(Duration::from_secs(2)),
                focus: false,
            },
        );
        let state = q.state.clone();
        self._status = Some(cx.spawn_in(window, async move |this, cx| {
            let mut changes = state.changes();
            loop {
                let url = match state.get() {
                    QueryState {
                        value: Some(Ok(v)), ..
                    } => v
                        .get("url")
                        .and_then(Value::as_str)
                        .filter(|u| is_web(u))
                        .map(str::to_owned),
                    _ => None,
                };
                if let Some(url) = url {
                    let _ = this.update(cx, |b, cx| {
                        if b.src.is_empty() {
                            b.start(url, cx);
                        }
                    });
                    return;
                }
                if changes.next().await.is_none() {
                    return;
                }
            }
        }));
        self.status = Some(q);
    }

    /// The pane's first page: its webview is made.
    fn start(&mut self, src: String, cx: &mut Context<Self>) {
        self.src = src;
        self.status = None;
        self._status = None;
        if let Some((h, id)) = &self.pane {
            h.load(*id, &self.src);
        }
        self.show_url(cx);
        cx.notify();
    }

    /// The host's SOCKS proxy, from its settings (each render: given again only when it changes).
    pub fn set_proxy(&mut self, proxy: Option<String>) {
        if self.proxy.as_ref() == Some(&proxy) {
            return;
        }
        if let Some((h, _)) = &self.pane {
            h.proxy(proxy.as_deref());
        }
        self.proxy = Some(proxy);
    }

    /// Closed: kept off-screen for the agent.
    pub fn hide(&mut self) {
        if !std::mem::replace(&mut self.shown, false) {
            return;
        }
        if let Some((h, id)) = &self.pane {
            h.place(*id, None, false);
        }
    }

    /// Opened again.
    pub fn show(&mut self, cx: &mut Context<Self>) {
        if !self.shown {
            self.shown = true;
            cx.notify();
        }
    }

    fn go(&mut self, to: String, cx: &mut Context<Self>) {
        self.error = None;
        self.went = to.clone();
        if self.src.is_empty() {
            self.start(to, cx);
        } else if let Some((h, id)) = &self.pane {
            h.load(*id, &to);
        }
        cx.notify();
    }

    fn command(&self, command: &str) {
        if let Some((h, id)) = &self.pane {
            h.command(*id, command);
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.address.read(cx).text();
        let to = huntaway_shared::browser_url::browser_url(&text);
        self.bad = to.is_none();
        let (bad, empty) = (self.bad, text.is_empty());
        self.address
            .update(cx, |i, cx| i.set_style(address_style(bad, empty), cx));
        let Some(to) = to else {
            cx.notify();
            return;
        };
        self.editing = false;
        window.blur(cx);
        self.go(to, cx);
    }

    fn event(&mut self, e: PaneEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            PaneEvent::Loading(on) => {
                self.loading = on;
                if on {
                    self.error = None;
                }
            }
            PaneEvent::Navigated(to) => {
                // Only a web page's address is kept (not an error page's): the pane starts from it next time.
                if is_web(&to)
                    && let Some(store) = &self.store
                {
                    store.set_raw(&saved_key(&self.host_id, &self.task_id), Some(&to));
                }
                self.went = to;
                self.show_url(cx);
            }
            PaneEvent::Title(t) => self.title = t,
            PaneEvent::Nav { back, forward } => {
                self.back = back;
                self.forward = forward;
            }
            PaneEvent::Failed(why) => self.error = Some(why),
            PaneEvent::Attached => {
                self.attached = true;
                self.connect(window, cx);
            }
            PaneEvent::Relay { on, problem } => {
                if on {
                    self.retries = 0;
                }
                if problem
                    .as_deref()
                    .is_some_and(|p| p.starts_with("The page's debugger"))
                {
                    self.attached = false;
                }
                self.relay_on = on;
                self.relay_problem = problem;
            }
            PaneEvent::RelayClosed => {
                self.relay_on = false;
                if self.attached {
                    self.retry_later(
                        "The agent's connection to this browser closed: trying again…",
                        window,
                        cx,
                    );
                }
            }
        }
        cx.notify();
    }

    /// Gives the server the page: a ticket from `browser.pane`, and the socket it opens.
    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (client, host, task) = (
            self.client.clone(),
            self.host_id.clone(),
            self.task_id.clone(),
        );
        self.retry = Some(cx.spawn_in(window, async move |this, cx| {
            let opened = client
                .mutate(&host, "browser.pane", json!({ "task_id": task }))
                .await;
            let url = match opened
                .ok()
                .as_ref()
                .and_then(|v| v.get("ticket"))
                .and_then(Value::as_str)
            {
                Some(ticket) => client
                    .host_socket_url(
                        &host,
                        &format!("/api/browser/{}", encode_component(ticket)),
                        "",
                    )
                    .await
                    .ok(),
                None => None,
            };
            let _ = this.update_in(cx, |b, window, cx| match (url, &b.pane) {
                (Some(url), Some((h, id))) => h.relay(*id, &url),
                _ => b.retry_later(
                    "The agent can't reach this browser: trying again…",
                    window,
                    cx,
                ),
            });
        }));
    }

    fn retry_later(&mut self, why: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.relay_on = false;
        self.relay_problem = Some(why.to_owned());
        self.retries += 1;
        let wait = backoff(self.retries);
        self.retry = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update_in(cx, |b, window, cx| {
                if b.attached {
                    b.connect(window, cx);
                }
            });
        }));
        cx.notify();
    }

    fn bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let can_go = !self.src.is_empty();
        let loading = self.loading;
        let url = self.url();
        let close = self.on_close.clone();
        let (b, f, r) = (this.clone(), this.clone(), this.clone());
        let dot_title = if self.relay_on {
            "The agent uses this browser".to_owned()
        } else {
            self.relay_problem
                .clone()
                .unwrap_or_else(|| "The agent isn't connected to this browser".into())
        };
        let dot = if self.relay_on {
            tw::emerald_400()
        } else if self.relay_problem.is_none() {
            theme::faint()
        } else {
            tw::amber_400()
        };
        let d = this.clone();
        let reload_url = url.clone();
        let failed = self.error.is_some();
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
                IconButton::new("webview-back", Icon::ArrowLeft, 14.)
                    .title("Back")
                    .disabled(!self.back)
                    .on_click(move |_, _, cx| b.read(cx).command("back")),
            )
            .child(
                IconButton::new("webview-forward", Icon::ArrowRight, 14.)
                    .title("Forward")
                    .disabled(!self.forward)
                    .on_click(move |_, _, cx| f.read(cx).command("forward")),
            )
            .child(
                IconButton::new(
                    "webview-reload",
                    if loading { Icon::X } else { Icon::RotateCw },
                    if loading { 14. } else { 13. },
                )
                .title(if loading { "Stop loading" } else { "Reload" })
                .disabled(!can_go)
                .on_click(move |_, _, cx| {
                    r.update(cx, |v, cx| {
                        if loading {
                            v.command("stop")
                        } else if failed && !reload_url.is_empty() {
                            v.go(reload_url.clone(), cx)
                        } else {
                            v.command("reload")
                        }
                    })
                }),
            )
            .child(
                div()
                    .mx(px(4.))
                    .min_w_0()
                    .flex_1()
                    .child(self.address.clone()),
            )
            .child(
                div()
                    .id("webview-relay")
                    .mx(px(4.))
                    .size(px(6.))
                    .flex_none()
                    .rounded_full()
                    .bg(dot)
                    .tooltip(huntaway_widgets::tooltip::text(dot_title.clone()))
                    .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Text).title(dot_title)),
            )
            .child(
                IconButton::new("webview-devtools", Icon::Bug, 14.)
                    .title("The page's DevTools")
                    .disabled(!can_go)
                    .on_click(move |_, _, cx| d.read(cx).command("devtools")),
            )
            .child(
                IconButton::new("webview-open", Icon::ExternalLink, 13.)
                    .title("Open in your browser")
                    .disabled(url.is_empty())
                    .on_click(move |_, _, cx| huntaway_widgets::links::open_url(cx, &url)),
            )
            .child(
                IconButton::new("webview-close", Icon::X, 15.)
                    .title("Close the browser")
                    .on_click(move |_, w, cx| close(w, cx)),
            )
            .into_any_element()
    }
}

fn saved_key(host: &str, task: &str) -> String {
    format!("ia.browser:{host}:{task}")
}

impl Drop for BrowserWebview {
    fn drop(&mut self) {
        if let Some((h, id)) = self.pane.take() {
            h.close(id);
        }
    }
}

impl Render for BrowserWebview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut area = div().relative().min_h_0().flex_1();
        if self.src.is_empty() {
            area = area.child(div().absolute().inset_0().child(no_page(None)));
        } else if let Some((h, id)) = self.pane.clone().filter(|_| self.shown) {
            let invisible = self.error.is_some();
            area = area.child(
                canvas(
                    move |bounds, window, _| {
                        let clip = bounds.intersect(&window.content_mask().bounds);
                        h.place(id, Some((bounds, clip)), invisible);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        }
        if let Some(why) = self.error.clone() {
            let url = self.url();
            let this = cx.entity();
            area = area.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .p(px(24.))
                    .text_center()
                    .text_px(13.)
                    .text_color(theme::muted())
                    .child(
                        div()
                            .max_w(px(448.))
                            .text_color(tw::red_400())
                            .child(huntaway_a11y::text(why)),
                    )
                    .when(!url.is_empty(), |d| {
                        d.child(
                            div()
                                .id("webview-retry")
                                .rounded(px(6.))
                                .border_1()
                                .border_color(theme::line())
                                .px(px(12.))
                                .py(px(4.))
                                .text_color(theme::fg())
                                .hover(|s| s.bg(white(0.05)))
                                .child(huntaway_a11y::text("Retry"))
                                .on_click(move |_, _, cx| {
                                    this.update(cx, |v, cx| v.go(url.clone(), cx))
                                })
                                .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button)),
                        )
                    }),
            );
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_pages_start_the_pane() {
        assert!(is_web("http://127.0.0.1:9/"));
        assert!(is_web("https://example.com"));
        assert!(!is_web("about:blank"));
        assert!(!is_web(""));
    }

    #[test]
    fn the_relay_backs_off_to_ten_seconds() {
        assert_eq!(backoff(1), Duration::from_millis(1000));
        assert_eq!(backoff(4), Duration::from_millis(8000));
        assert_eq!(backoff(9), Duration::from_millis(10_000));
    }
}
