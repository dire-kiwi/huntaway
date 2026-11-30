//! A task's terminal (Terminal.tsx's `TerminalPane`): its tmux session on its host in huntaway-term's
//! [`TerminalView`], over `/api/terminal/<ticket>` with a ticket from `terminal.open` for each connection. Binary
//! frames carry output and input; JSON text frames `ready` and `ping` from the host, `resize`, `ack` and `pong` to it.
//! Output is acknowledged once the terminal has taken it (a batch at a time, as xterm.js's 5 ms debounce does), and
//! the host pauses while too much isn't (384 KiB). A drop is tried again (six times, from 250 ms up to 2 s) on a reset
//! terminal; a close with 1000 is the session ending, 1011 an error. With a tool, the session runs one of the host's
//! terminal tools, kept alive every 30 seconds while the pane is open, and Close ends it.

use std::time::Duration;

use futures::{FutureExt, StreamExt};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render,
    Styled, Task, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::query::{Query, QueryOptions, QueryState};
use huntaway_client::route::encode_component;
use huntaway_client::runtime::{SocketEvent, close_code};
use huntaway_protocol::contracts::TerminalTool;
use huntaway_protocol::rpc::terminal::TerminalStatus;
use huntaway_term::view::{TerminalEvent, TerminalView};
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use super::model;

/// How often an open tool's session is renewed (terminalTools.ts's `KEEPALIVE`).
const KEEPALIVE: Duration = Duration::from_secs(30);
/// A connection that lasted this long starts its retries over.
const STABLE: Duration = Duration::from_secs(5);
const RETRIES: u32 = 6;

#[derive(Debug, Clone, PartialEq)]
enum Conn {
    Connecting,
    Open,
    Ended,
    Error(String),
}

/// A connection's way out to the host.
struct Out {
    text: futures::channel::mpsc::UnboundedSender<String>,
    binary: futures::channel::mpsc::UnboundedSender<Vec<u8>>,
}

impl Out {
    fn json(&self, v: Value) {
        let _ = self.text.unbounded_send(v.to_string());
    }
}

pub struct TerminalPane {
    client: Client,
    host: String,
    task_id: String,
    tool: Option<TerminalTool>,
    on_close: Option<crate::browser::OnClose>,
    status: Query,
    conn: Conn,
    view: Entity<TerminalView>,
    out: Option<Out>,
    retries: u32,
    /// A connection is wanted (the status said it can be had, and the view knows its size).
    started: bool,
    io: Option<Task<()>>,
    _subscriptions: Vec<gpui::Subscription>,
    _status: Task<()>,
    _keepalive: Option<Task<()>>,
}

impl TerminalPane {
    pub fn new(
        client: Client,
        host: &str,
        task_id: &str,
        tool: Option<TerminalTool>,
        on_close: Option<crate::browser::OnClose>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        thread_local!(static FONTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
        if !FONTS.replace(true)
            && let Err(e) = huntaway_term::view::load_fonts(cx)
        {
            log::error!("failed to load the terminal's bold face: {e:#}");
        }
        let status = client.query(
            host,
            "terminal.status",
            json!({ "task_id": task_id, "tool": tool.as_ref().map(|t| t.id.clone()) }),
            QueryOptions::default(),
        );
        let changes = status.state.clone();
        let watch = cx.spawn_in(window, async move |this, cx| {
            let mut changes = changes.changes();
            while changes.next().await.is_some() {
                if this
                    .update_in(cx, |p, window, cx| {
                        p.maybe_start(window, cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        let keepalive = tool.as_ref().map(|t| {
            let (client, host, task, tool) = (
                client.clone(),
                host.to_owned(),
                task_id.to_owned(),
                t.id.clone(),
            );
            cx.spawn(async move |_, cx| {
                loop {
                    let _ = client
                        .call(
                            &host,
                            "terminal.keepalive",
                            json!({ "task_id": task, "tool": tool }),
                        )
                        .await;
                    cx.background_executor().timer(KEEPALIVE).await;
                }
            })
        });
        let mut pane = Self {
            client,
            host: host.to_owned(),
            task_id: task_id.to_owned(),
            tool,
            on_close,
            status,
            conn: Conn::Connecting,
            view: cx.new(|cx| TerminalView::new(window, cx)),
            out: None,
            retries: 0,
            started: false,
            io: None,
            _subscriptions: vec![],
            _status: watch,
            _keepalive: keepalive,
        };
        pane.watch_view(window, cx);
        pane
    }

    fn watch_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view.update(cx, |v, _| {
            v.blink = !huntaway_widgets::reduced_motion();
            // `py-1 pl-2`.
            v.padding = gpui::size(px(8.), px(8.));
        });
        let sub = cx.subscribe_in(
            &self.view,
            window,
            |p, _, e: &TerminalEvent, window, cx| match e {
                TerminalEvent::Input(bytes) => {
                    if let Some(out) = &p.out {
                        let _ = out.binary.unbounded_send(bytes.clone());
                    }
                }
                TerminalEvent::Resize { cols, rows } => {
                    if let Some(out) = &p.out {
                        out.json(json!({ "type": "resize", "cols": cols, "rows": rows }));
                    }
                    p.maybe_start(window, cx);
                }
                TerminalEvent::OpenLink(url) => huntaway_widgets::links::open_url(cx, url),
            },
        );
        self._subscriptions = vec![sub];
    }

    /// The status as last read: None until it has been; unavailable with why when it couldn't be read.
    fn status(&self) -> Option<TerminalStatus> {
        match self.status.state.get() {
            QueryState {
                value: Some(Ok(v)), ..
            } => serde_json::from_value(v).ok(),
            QueryState {
                value: Some(Err(e)),
                ..
            } => Some(TerminalStatus {
                available: false,
                running: false,
                cwd: None,
                reason: model::error_text(&e),
                tool: None,
            }),
            _ => None,
        }
    }

    fn maybe_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.started
            || !self.status().is_some_and(|s| s.available)
            || !self.view.read(cx).fitted()
        {
            return;
        }
        self.started = true;
        self.connect(window, cx);
    }

    /// Coming back to the tab: the terminal takes the keyboard.
    pub fn activate(&self, window: &mut Window, cx: &mut App) {
        if self.conn == Conn::Open {
            let h = self.view.focus_handle(cx);
            h.focus(window, cx);
        }
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.conn = Conn::Connecting;
        self.out = None;
        let (cols, rows) = self.view.read(cx).size();
        let (client, host, task) = (self.client.clone(), self.host.clone(), self.task_id.clone());
        let tool = self.tool.as_ref().map(|t| t.id.clone());
        let view = self.view.clone();
        self.io = Some(cx.spawn_in(window, async move |this, cx| {
            let opened = client
                .mutate(
                    &host,
                    "terminal.open",
                    json!({ "task_id": task, "tool": tool }),
                )
                .await;
            let url = match opened {
                Ok(v) => match v.get("ticket").and_then(Value::as_str) {
                    Some(ticket) => {
                        let path = format!("/api/terminal/{}", encode_component(ticket));
                        client
                            .host_socket_url(&host, &path, &format!("?cols={cols}&rows={rows}"))
                            .await
                    }
                    None => Err("Can't reach the terminal".to_owned()),
                },
                Err(e) => {
                    Err(model::error_text(&e).unwrap_or_else(|| "Can't reach the terminal".into()))
                }
            };
            let socket = match url {
                Ok(url) => client.connect(&url).await,
                Err(e) => Err(e),
            };
            let socket = match socket {
                Ok(s) => s,
                Err(why) => {
                    let _ = this.update_in(cx, |p, window, cx| p.retry(why, window, cx));
                    return;
                }
            };
            let opened_at = web_time::Instant::now();
            let send_size = |out: &Out, view: &Entity<TerminalView>, cx: &mut App| {
                let (cols, rows) = view.read(cx).size();
                out.json(json!({ "type": "resize", "cols": cols, "rows": rows }));
            };
            let out = Out {
                text: socket.send.clone(),
                binary: socket.binary.clone(),
            };
            let _ = cx.update(|_, cx| send_size(&out, &view, cx));
            let _ = this.update(cx, |p, _| p.out = Some(out));
            let mut events = socket.events;
            // The size again once the session has said something (a relayed socket's URL carries none).
            let mut sized = false;
            let mut why = "Can't reach the terminal".to_owned();
            let mut code = None;
            'read: while let Some(first) = events.next().await {
                let mut unacked = 0usize;
                let mut next = Some(first);
                // Everything that has come, then one acknowledgement for it.
                while let Some(event) = next.take() {
                    match event {
                        SocketEvent::Text(t) => {
                            let kind = serde_json::from_str::<Value>(&t).ok().and_then(|v| {
                                v.get("type").and_then(Value::as_str).map(str::to_owned)
                            });
                            match kind.as_deref() {
                                Some("ready") => {
                                    let _ = this.update_in(cx, |p, window, cx| {
                                        p.conn = Conn::Open;
                                        let h = p.view.focus_handle(cx);
                                        h.focus(window, cx);
                                        cx.notify();
                                    });
                                }
                                Some("ping") => {
                                    let _ = socket.send.unbounded_send(r#"{"type":"pong"}"#.into());
                                }
                                _ => {}
                            }
                        }
                        SocketEvent::Binary(bytes) => {
                            if !sized {
                                sized = true;
                                let _ = this.update(cx, |p, cx| {
                                    if let Some(out) = &p.out {
                                        send_size(out, &p.view, cx);
                                    }
                                });
                            }
                            unacked += bytes.len();
                            view.update(cx, |v, cx| v.write(&bytes, cx));
                        }
                        SocketEvent::Closed(w) => {
                            if let Some((c, reason)) = close_code(&w) {
                                code = Some(c);
                                if !reason.is_empty() {
                                    why = reason.to_owned();
                                }
                            }
                            break 'read;
                        }
                    }
                    next = events.next().now_or_never().flatten();
                }
                if unacked > 0 {
                    let _ = socket
                        .send
                        .unbounded_send(json!({ "type": "ack", "bytes": unacked }).to_string());
                }
            }
            let _ = this.update_in(cx, |p, window, cx| {
                p.out = None;
                if opened_at.elapsed() >= STABLE {
                    p.retries = 0;
                }
                match code {
                    Some(1000) => p.conn = Conn::Ended,
                    Some(1011) => p.conn = Conn::Error(why),
                    _ => p.retry(why, window, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// A drop: tried again after a while on a reset terminal (tmux repaints it), up to six times.
    fn retry(&mut self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.retries >= RETRIES {
            self.conn = Conn::Error(why);
            cx.notify();
            return;
        }
        self.retries += 1;
        self.conn = Conn::Connecting;
        let wait = Duration::from_millis((250u64 << self.retries).min(2000));
        self.io = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update_in(cx, |p, window, cx| {
                p.view.update(cx, |v, cx| v.reset(cx));
                p.connect(window, cx);
            });
        }));
        cx.notify();
    }

    /// Starting over (Restart, Reconnect): a new terminal on a new connection.
    fn again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.io = None;
        self.out = None;
        self.retries = 0;
        self.started = false;
        self.conn = Conn::Connecting;
        self.view = cx.new(|cx| TerminalView::new(window, cx));
        self.watch_view(window, cx);
        cx.notify();
    }

    fn kill(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (client, host) = (self.client.clone(), self.host.clone());
        let payload =
            json!({ "task_id": self.task_id, "tool": self.tool.as_ref().map(|t| t.id.clone()) });
        cx.spawn_in(window, async move |this, cx| {
            let _ = client.mutate(&host, "terminal.kill", payload).await;
            let _ = this.update_in(cx, |p, window, cx| then(p, window, cx));
        })
        .detach();
    }

    fn header(&self, status: Option<&TerminalStatus>, cx: &mut Context<Self>) -> AnyElement {
        let tool = self.tool.clone();
        let cwd = status.and_then(|s| s.cwd.clone()).unwrap_or_default();
        let this = cx.entity();
        let restart_title = match &tool {
            Some(t) => format!("End {} and start it again", t.name),
            None => "End the session and start a new shell".into(),
        };
        let restart = Button::new("terminal-restart")
            .small()
            .ghost()
            .icon(Icon::RotateCcw, 12.)
            .label("Restart")
            .title(restart_title)
            .on_click({
                let this = this.clone();
                move |_, w, cx| {
                    this.update(cx, |p, cx| {
                        p.kill(w, cx, |p, window, cx| p.again(window, cx))
                    })
                }
            });
        let end = match (&self.on_close, &tool) {
            (Some(close), t) => {
                let close = close.clone();
                Button::new("terminal-close")
                    .small()
                    .ghost()
                    .icon(Icon::X, 12.)
                    .label("Close")
                    .title(format!(
                        "End {} and close it",
                        t.as_ref().map_or("the session", |t| t.name.as_str())
                    ))
                    .on_click(move |_, w, cx| close(w, cx))
            }
            (None, _) => Button::new("terminal-end")
                .small()
                .ghost()
                .icon(Icon::Square, 11.)
                .label("End")
                .title("End the tmux session")
                .disabled(self.conn != Conn::Open)
                .on_click(move |_, w, cx| this.update(cx, |p, cx| p.kill(w, cx, |_, _, _| {}))),
        };
        let mono = |text: String, color: gpui::Rgba| {
            div()
                .font_family(theme::MONO)
                .text_color(color)
                .whitespace_nowrap()
                .child(huntaway_a11y::text(text))
        };
        div()
            .flex()
            .flex_none()
            .h(px(36.))
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(12.))
            // Chromium puts what's centred in the 35px half a pixel down (8.5) and its text a pixel down; GPUI's whole
            // pixels put it a pixel up.
            .pt(px(1.))
            .text_px(12.)
            .line_height(px(18.))
            .child(icon(
                if tool.is_some() {
                    Icon::SquareTerminal
                } else {
                    Icon::TerminalSquare
                },
                13.,
                theme::faint(),
            ))
            .when_some(tool.as_ref(), |d, t| {
                d.child(mono(t.command.clone(), theme::muted()).flex_none())
            })
            .child(
                mono(
                    format!(
                        "{}{cwd}",
                        if tool.is_some() && !cwd.is_empty() {
                            "in "
                        } else {
                            ""
                        }
                    ),
                    theme::faint(),
                )
                .min_w_0()
                .truncate(),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(theme::faint())
                    .when(self.conn == Conn::Connecting, |d| {
                        d.child(huntaway_widgets::loading::spinner(12., theme::faint()))
                            .child(huntaway_a11y::text("Connecting…"))
                    })
                    .when(self.conn == Conn::Open, |d| {
                        d.child(huntaway_a11y::text("tmux"))
                    }),
            )
            .child(restart)
            .child(end)
            .into_any_element()
    }

    fn overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (message, ended) = match &self.conn {
            Conn::Ended => (
                match &self.tool {
                    Some(t) => format!("{} exited.", t.name),
                    None => "Session ended.".to_owned(),
                },
                true,
            ),
            Conn::Error(why) => (format!("Terminal disconnected: {why}"), false),
            _ => return None,
        };
        let again_label = if !ended {
            "Reconnect".to_owned()
        } else {
            match &self.tool {
                Some(t) => format!("Start {} again", t.name),
                None => "Start a new session".to_owned(),
            }
        };
        let this = cx.entity();
        let close = self.on_close.clone().filter(|_| ended);
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .bg(alpha(theme::bg(), 0.85))
                .text_px(13.)
                .text_color(theme::muted())
                .child(div().child(huntaway_a11y::text(message)))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            Button::new("terminal-again")
                                .small()
                                .primary()
                                .label(again_label)
                                .on_click(move |_, w, cx| this.update(cx, |p, cx| p.again(w, cx))),
                        )
                        .when_some(close, |d, close| {
                            d.child(
                                Button::new("terminal-close-ended")
                                    .small()
                                    .ghost()
                                    .label("Close")
                                    .on_click(move |_, w, cx| close(w, cx)),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

impl Render for TerminalPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.status();
        if let Some(s) = status.as_ref().filter(|s| !s.available) {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(32.))
                .text_center()
                .text_px(13.)
                .text_color(theme::muted())
                .child(huntaway_a11y::text(format!(
                    "Terminal unavailable: {}",
                    s.reason.as_deref().unwrap_or("unknown reason")
                )))
                .into_any_element();
        }
        let _ = window;
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.header(status.as_ref(), cx))
            .child(
                div()
                    .relative()
                    .min_h_0()
                    .flex_1()
                    .bg(theme::bg())
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .py(px(4.))
                            .pl(px(8.))
                            .child(self.view.clone()),
                    )
                    .children(self.overlay(cx)),
            )
            .into_any_element()
    }
}

/// A terminal tool's tab (`tool:<id>`).
pub fn tool_tab(id: &str) -> String {
    format!("tool:{id}")
}
