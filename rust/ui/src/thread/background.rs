//! What the task's agent left going (HA-405; apps/web's thread/Background.tsx), over its composer: the shells it has
//! running in the background (a dev server, a watcher), each with a Stop that ends it and leaves the agent be, and the
//! servers its processes listen on, with Open, Forward port (HE-81: shared with tailcat, for a client on another
//! machine; HE-92: not in the desktop app on the task's host itself; [`crate::forward_port`]) and Stop. Once the agent's
//! turn has ended with only those left it's idle, not working, and a message reaches it at once.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, FontWeight, Hsla, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_protocol::domain::{
    BackgroundItem, BackgroundItemKind, PortForward, Task, TaskServer,
};
use huntaway_widgets::loading::spinner;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::ThreadView;
use super::model::millis_of;
use crate::forward_port::{forward_command, forwarder, on_task_host};
use crate::model::background_label;

/// Where a server the task's processes listen on is opened (packages/client's `serverUrl`): on this machine, unless it
/// listens on every address, when it is on the board's host as the page reaches it (`here`, its hostname).
pub(crate) fn server_url(s: &TaskServer, here: &str) -> String {
    let any = s.address == "0.0.0.0" || s.address == "::";
    let host = if any && !matches!(here, "" | "localhost" | "127.0.0.1" | "[::1]") {
        here
    } else {
        "localhost"
    };
    if host.contains(':') && !host.starts_with('[') {
        format!("http://[{host}]:{}", s.port)
    } else {
        format!("http://{host}:{}", s.port)
    }
}

/// The hostname in a URL (`location.hostname`: an IPv6 address in its brackets).
fn hostname(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if host.starts_with('[') {
        return host.find(']').map_or(host, |end| &host[..=end]);
    }
    host.split(':').next().unwrap_or_default()
}

/// The host's share of a server as Forward port last gave it, and where the desktop app forwarded it (or why it didn't).
struct Shared {
    share: PortForward,
    local: Option<String>,
    error: Option<String>,
    copied: bool,
}

/// What's going on with a server's row.
#[derive(Default)]
struct Row {
    stopping: bool,
    /// `tasks.forwardServer`, then the desktop app's forward.
    forwarding: bool,
    shared: Option<Shared>,
}

pub struct BackgroundBanner {
    client: Client,
    host: String,
    thread: Entity<ThreadView>,
    err: Option<String>,
    /// The shells being stopped, by id.
    stopping: HashSet<String>,
    /// By port and pid: a server that stops and starts again is another's row.
    rows: HashMap<(i64, i64), Row>,
    _follow: gpui::Subscription,
    _tick: Option<gpui::Task<()>>,
}

/// What a press of a row's button does.
type Press = Box<dyn Fn(&mut BackgroundBanner, &mut Context<BackgroundBanner>)>;

/// The shells and the servers the banner shows for `task`.
fn shown(task: &Task) -> (Vec<BackgroundItem>, Vec<TaskServer>) {
    let shells = match &task.background_work {
        Some(w) if task.running => w
            .tasks
            .iter()
            .filter(|b| b.kind != BackgroundItemKind::Subagent)
            .cloned()
            .collect(),
        _ => vec![],
    };
    (shells, task.servers.clone())
}

/// A line of text cut at its end, its parts in their colours.
fn line(parts: &[(&str, Hsla)]) -> huntaway_a11y::Semantic {
    let text: String = parts.iter().map(|(t, _)| *t).collect();
    let runs = parts
        .iter()
        .filter(|(t, _)| !t.is_empty())
        .map(|(t, color)| gpui::TextRun {
            len: t.len(),
            font: gpui::Font {
                weight: FontWeight::NORMAL,
                ..gpui::font(theme::SANS)
            },
            color: *color,
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect();
    huntaway_a11y::styled(gpui::StyledText::new(text).with_runs(runs))
}

/// A row button's icon, in its text's colour as it's hovered.
fn button_icon(i: Icon, group: &SharedString) -> AnyElement {
    icon(i, 10., theme::muted())
        .group_hover(group.clone(), |s| s.text_color(theme::fg()))
        .into_any_element()
}

/// The filled square of a Stop (`<Square size={9} fill="currentColor" />`).
fn stop_icon(group: &SharedString) -> AnyElement {
    div()
        .flex()
        .size(px(9.))
        .items_center()
        .justify_center()
        .child(
            div()
                .size(px(7.5))
                .rounded(px(1.1))
                .bg(theme::muted())
                .group_hover(group.clone(), |s| s.bg(theme::fg())),
        )
        .into_any_element()
}

impl BackgroundBanner {
    pub fn new(
        client: Client,
        host: String,
        thread: Entity<ThreadView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let follow = cx.observe(&thread, |_, _, cx| cx.notify());
        Self {
            client,
            host,
            thread,
            err: None,
            stopping: HashSet::new(),
            rows: HashMap::new(),
            _follow: follow,
            _tick: None,
        }
    }

    fn task_id(&self, cx: &Context<Self>) -> Option<String> {
        self.thread.read(cx).task().map(|t| t.id.clone())
    }

    fn stop_shell(&mut self, id: String, cx: &mut Context<Self>) {
        self.err = None;
        self.stopping.insert(id.clone());
        let call = self.client.mutate(
            &self.host,
            "tasks.stopBackground",
            json!({ "id": self.task_id(cx), "background_id": id }),
        );
        cx.spawn(async move |this, cx| {
            let r = call.await;
            let _ = this.update(cx, |v, cx| {
                v.stopping.remove(&id);
                v.fail("Couldn't stop it", r.err());
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn stop_server(&mut self, key: (i64, i64), cx: &mut Context<Self>) {
        self.err = None;
        self.rows.entry(key).or_default().stopping = true;
        let call = self.client.mutate(
            &self.host,
            "tasks.stopServer",
            json!({ "id": self.task_id(cx), "port": key.0 }),
        );
        cx.spawn(async move |this, cx| {
            let r = call.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(row) = v.rows.get_mut(&key) {
                    row.stopping = false;
                }
                v.fail("Couldn't stop the server", r.err());
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Asks the host to share the server, then the desktop app (if this is it) to forward it here, and opens it there.
    fn forward(&mut self, key: (i64, i64), cx: &mut Context<Self>) {
        self.err = None;
        self.rows.entry(key).or_default().forwarding = true;
        let host = self.host.clone();
        let call = self.client.mutate(
            &host,
            "tasks.forwardServer",
            json!({ "id": self.task_id(cx), "port": key.0 }),
        );
        let app = forwarder(cx).filter(|f| f.forwards());
        cx.spawn(async move |this, cx| {
            let share = match call.await {
                Ok(v) => serde_json::from_value::<PortForward>(v).map_err(|e| Some(e.to_string())),
                Err(e) => Err(crate::task::model::error_text(&e)),
            };
            let shared = match share {
                Ok(share) => {
                    let local = match app {
                        Some(app) => Some(app.forward(&share.address, share.port, &host).await),
                        None => None,
                    };
                    let (local, error) = match local {
                        Some(Ok(url)) => (Some(url), None),
                        Some(Err(e)) => (None, Some(e)),
                        None => (None, None),
                    };
                    Ok(Shared {
                        share,
                        local,
                        error,
                        copied: false,
                    })
                }
                Err(e) => Err(e.unwrap_or_else(|| "no answer".into())),
            };
            // Its page opens with the thread left too.
            if let Some(url) = shared.as_ref().ok().and_then(|s| s.local.as_ref()) {
                cx.update(|cx| huntaway_widgets::links::open_url(cx, url));
            }
            let _ = this.update(cx, |v, cx| {
                let row = v.rows.entry(key).or_default();
                row.forwarding = false;
                match shared {
                    Ok(shared) => row.shared = Some(shared),
                    Err(e) => v.err = Some(format!("Couldn't forward the port: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn fail(&mut self, what: &str, e: Option<huntaway_client::CallError>) {
        if let Some(why) = e.as_ref().and_then(crate::task::model::error_text) {
            self.err = Some(format!("{what}: {why}"));
        }
    }

    /// A row's button (`RowButton`): its spinner before it while it's busy, and no press.
    fn button(
        id: String,
        label: &'static str,
        title: impl Into<SharedString>,
        busy: bool,
        glyph: impl FnOnce(&SharedString) -> Option<AnyElement>,
        press: Press,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = SharedString::from(id);
        let title: SharedString = title.into();
        div()
            .id(group.clone())
            .group(group.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .rounded(px(6.))
            .px(px(6.))
            .py(px(2.))
            .text_px(11.)
            .text_color(theme::muted())
            .hover(|s| s.bg(white(0.05)).text_color(theme::fg()))
            .tooltip(huntaway_widgets::tooltip::text(title.clone()))
            .when(busy, |d| d.opacity(0.6).child(spinner(10., theme::muted())))
            .when(!busy, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |v, _, _, cx| press(v, cx)))
            })
            .children(glyph(&group))
            .child(label)
            .a11y(huntaway_a11y::button(label).title(title).disabled(busy))
            .into_any_element()
    }

    fn shell_row(
        &self,
        i: usize,
        b: &BackgroundItem,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (fg, faint): (Hsla, Hsla) = (theme::fg().into(), theme::faint().into());
        let label = background_label(b);
        let title = [
            b.command.clone(),
            b.description
                .clone()
                .filter(|d| b.command.as_ref() != Some(d)),
        ]
        .into_iter()
        .flatten()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
        let since = b
            .since
            .as_deref()
            .and_then(millis_of)
            .map(|at| format!(" · running {}", crate::model::duration(now - at)))
            .unwrap_or_default();
        let stop = b.id.clone().filter(|id| !id.is_empty()).map(|id| {
            let stop = id.clone();
            Self::button(
                format!("stop-background-{id}"),
                "Stop",
                "Stop this background command. The agent keeps its conversation, and is told it stopped.",
                self.stopping.contains(&id),
                |g| Some(stop_icon(g)),
                Box::new(move |v, cx| v.stop_shell(stop.clone(), cx)),
                cx,
            )
        });
        let mut node = Node::new(Role::Generic);
        if let Some(id) = &b.id {
            node = node.attr("data-background-item", id.clone());
        }
        self.row(
            i,
            format!("background-{i}"),
            Icon::MonitorPlay,
            title,
            line(&[
                (
                    if b.waited {
                        "Waiting on: "
                    } else {
                        "Background: "
                    },
                    faint,
                ),
                (&label, fg),
                (&since, faint),
            ]),
        )
        .children(stop)
        .a11y(node)
        .into_any_element()
    }

    /// A row up to its buttons: its icon, and its text cut to fit, under `title`.
    /// Row `i` of the banner: 24.5px in the web UI, so 25 and 24 by turns here (`stacked_row`).
    fn row(
        &self,
        i: usize,
        id: String,
        glyph: Icon,
        title: String,
        text: huntaway_a11y::Semantic,
    ) -> gpui::Div {
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .h(px(crate::board::card::stacked_row(i, 24.5, 0.)))
            .child(icon(glyph, 12., theme::muted()))
            .child(
                div()
                    .id(SharedString::from(id))
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(theme::muted())
                    .when(!title.is_empty(), |d| {
                        d.tooltip(huntaway_widgets::tooltip::text(title.clone()))
                    })
                    .child(text)
                    .a11y(Node::new(Role::Generic).title(title)),
            )
    }

    fn server_row(&self, i: usize, s: &TaskServer, cx: &mut Context<Self>) -> AnyElement {
        let (fg, faint): (Hsla, Hsla) = (theme::fg().into(), theme::faint().into());
        let key = (s.port, s.pid);
        let port = s.port;
        let row = self.rows.get(&key);
        // HE-83: shown while the task says that share lasts (`forwarded`, when it started), so not once it ended or
        // another replaced it. A host older than HE-83 says neither, and it's shown until the row goes.
        let shared = row
            .and_then(|r| r.shared.as_ref())
            .filter(|g| g.share.since == s.forwarded);
        let url = server_url(s, hostname(&self.client.server_url()));
        let local_host = self.client.local_host_id().get();
        let here = on_task_host(
            &self.host,
            local_host.as_deref(),
            forwarder(cx).is_some_and(|f| f.server_here()),
        );
        let open = {
            let group = SharedString::from(format!("open-server-{port}"));
            let (title, to) = (format!("Open {url}"), url.clone());
            div()
                .id(group.clone())
                .group(group.clone())
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .rounded(px(6.))
                .px(px(6.))
                .py(px(2.))
                .text_px(11.)
                .text_color(theme::muted())
                .cursor_pointer()
                .hover(|s| s.bg(white(0.05)).text_color(theme::fg()))
                .tooltip(huntaway_widgets::tooltip::text(title.clone()))
                .on_click(move |_, _, cx| huntaway_widgets::links::open_url(cx, &to))
                .child(button_icon(Icon::ExternalLink, &group))
                .child("Open")
                .a11y(
                    Node::new(Role::Link)
                        .text("Open")
                        .title(title)
                        .attr("href", url)
                        .attr("target", "_blank"),
                )
        };
        let forwarding = row.is_some_and(|r| r.forwarding);
        let forward = (!here).then(|| {
            Self::button(
                format!("forward-server-{port}"),
                "Forward port",
                if s.forwarded.is_some() && shared.is_none() {
                    format!("Shared with tailcat: show how to make it localhost:{port} on this computer too")
                } else {
                    format!("Share this server with tailcat, so that it's localhost:{port} on this computer too, wherever the board's host is")
                },
                forwarding,
                |g| (!forwarding).then(|| button_icon(Icon::Cable, g)),
                Box::new(move |v, cx| v.forward(key, cx)),
                cx,
            )
        });
        let stop = Self::button(
            format!("stop-server-{port}"),
            "Stop",
            "Stop this server (its process group), not the agent",
            row.is_some_and(|r| r.stopping),
            |g| Some(stop_icon(g)),
            Box::new(move |v, cx| v.stop_server(key, cx)),
            cx,
        );
        let at = format!("localhost:{port}");
        let command = format!(" · {}", s.command);
        let detached = if s.detached {
            " · outlives its run"
        } else {
            ""
        };
        let is_shared = if s.forwarded.is_some() {
            " · Shared with tailcat"
        } else {
            ""
        };
        let first = self
            .row(
                i,
                format!("server-{port}-{}", s.pid),
                Icon::Globe,
                format!(
                    "{}\nListening on {}:{port} (pid {})",
                    s.command, s.address, s.pid
                ),
                line(&[
                    (&at, fg),
                    (detached, faint),
                    (is_shared, faint),
                    (&command, faint),
                ]),
            )
            .child(open)
            .children(forward)
            .child(stop)
            .a11y(Node::new(Role::Generic).attr("data-server-port", port.to_string()));
        div()
            .flex()
            .flex_col()
            .child(first)
            .children(shared.map(|g| self.forwarded(key, g, cx)))
            .into_any_element()
    }

    /// Where a forward of the server is (`Forwarded`): the desktop app's local URL, or the command to run here.
    fn forwarded(&self, key: (i64, i64), g: &Shared, cx: &mut Context<Self>) -> AnyElement {
        let port = g.share.port;
        let node = Node::new(Role::Generic).attr("data-server-forward", port.to_string());
        let link = |id: String, url: String, label: String| {
            let to = url.clone();
            div()
                .id(SharedString::from(id))
                .min_w_0()
                .truncate()
                .text_color(theme::muted())
                .cursor_pointer()
                .hover(|s| s.text_color(theme::fg()).underline())
                .on_click(move |_, _, cx| huntaway_widgets::links::open_url(cx, &to))
                .child(label.clone())
                .a11y(
                    Node::new(Role::Link)
                        .text(label)
                        .attr("href", url)
                        .attr("target", "_blank"),
                )
        };
        let body = div()
            .min_w_0()
            .pb(px(2.))
            .pl(px(20.))
            .text_px(11.)
            .text_color(theme::faint());
        if let Some(local) = &g.local {
            return body
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .flex_none()
                        .child(huntaway_a11y::text("Forwarded here with tailcat:")),
                )
                .child(link(
                    format!("forwarded-{port}"),
                    local.clone(),
                    local.clone(),
                ))
                .a11y(node)
                .into_any_element();
        }
        let command = forward_command(&g.share.address, port);
        let to_copy = command.clone();
        let copy = Self::button(
            format!("copy-forward-{port}"),
            if g.copied { "Copied" } else { "Copy" },
            "Copy the command",
            false,
            |g| Some(button_icon(Icon::Copy, g)),
            Box::new(move |v, cx| {
                crate::clipboard::copy_text(cx, &to_copy);
                if let Some(s) = v.rows.get_mut(&key).and_then(|r| r.shared.as_mut()) {
                    s.copied = true;
                }
                cx.notify();
            }),
            cx,
        );
        body.children(g.error.clone().filter(|e| !e.is_empty()).map(|e| {
            div()
                .text_color(tw::red_400())
                .child(huntaway_a11y::text(e))
        }))
        .child(self.how_to(port))
        .child(
            div()
                .mt(px(2.))
                .flex()
                .h(px(21.))
                .min_w_0()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .id(SharedString::from(format!("forward-command-{port}")))
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .rounded(px(4.))
                        .bg(gpui::black().opacity(0.2))
                        .px(px(6.))
                        .py(px(2.))
                        .mono()
                        .text_color(theme::muted())
                        .tooltip(huntaway_widgets::tooltip::text(command.clone()))
                        .child(command.clone())
                        .a11y(Node::new(Role::Code).text(command.clone()).title(command)),
                )
                .child(copy),
        )
        .a11y(node)
        .into_any_element()
    }

    /// What to do with the command, with its link to tailcat's page.
    fn how_to(&self, port: i64) -> AnyElement {
        const TAILCAT: &str = "https://tailscale.com/tailcat";
        let (before, name) = (
            "Run this on the computer to reach it from, with ",
            "tailcat",
        );
        let after = format!(
            ", then open localhost:{port} there. The address is a key to the server: keep it to yourself."
        );
        let at = before.len()..before.len() + name.len();
        let (muted, faint): (Hsla, Hsla) = (theme::muted().into(), theme::faint().into());
        let run = |len: usize, color: Hsla| gpui::TextRun {
            len,
            font: gpui::font(theme::SANS),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = gpui::StyledText::new(format!("{before}{name}{after}")).with_runs(vec![
            run(before.len(), faint),
            run(name.len(), muted),
            run(after.len(), faint),
        ]);
        let layout = text.layout().clone();
        div()
            .id(SharedString::from(format!("forward-how-{port}")))
            .child(huntaway_a11y::styled(text))
            .on_click(move |e, _, cx| {
                if layout
                    .index_for_position(e.position())
                    .is_ok_and(|i| at.contains(&i))
                {
                    huntaway_widgets::links::open_url(cx, TAILCAT);
                }
            })
            .into_any_element()
    }
}

impl Render for BackgroundBanner {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let task = self.thread.read(cx).task().cloned();
        let (shells, servers) = task.as_ref().map(|t| shown(t)).unwrap_or_default();
        // A row that's gone takes what it was doing with it.
        self.rows
            .retain(|k, _| servers.iter().any(|s| *k == (s.port, s.pid)));
        let counting = shells.iter().any(|b| b.since.is_some());
        if counting && self._tick.is_none() {
            self._tick = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        } else if !counting {
            self._tick = None;
        }
        if shells.is_empty() && servers.is_empty() {
            self.err = None;
            return div().into_any_element();
        }
        let idle = task
            .as_ref()
            .and_then(|t| t.background_work.as_ref())
            .is_some_and(|w| w.idle);
        let narrow = huntaway_widgets::narrow(window);
        let now = huntaway_widgets::time::now_ms();
        div()
            .flex_none()
            .px(px(if narrow { 8. } else { 20. }))
            .pb(px(8.))
            .child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(768.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::line())
                    .bg(alpha(theme::panel_2(), 0.6))
                    .px(px(12.))
                    .py(px(6.))
                    .text_px(12.)
                    .when(idle, |d| {
                        d.child(div().pb(px(2.)).text_px(11.).text_color(theme::faint()).child(
                            huntaway_a11y::text("The agent has ended its turn: this goes on in the background, and your messages reach it at once."),
                        ))
                    })
                    .children(
                        shells
                            .iter()
                            .enumerate()
                            .map(|(i, b)| self.shell_row(i, b, now, cx))
                            .collect::<Vec<_>>(),
                    )
                    .children(
                        servers
                            .iter()
                            .enumerate()
                            .map(|(i, s)| self.server_row(shells.len() + i, s, cx))
                            .collect::<Vec<_>>(),
                    )
                    .children(self.err.clone().map(|e| {
                        div()
                            .py(px(2.))
                            .text_px(11.)
                            .text_color(tw::red_400())
                            .child(huntaway_a11y::text(e))
                    })),
            )
            .a11y(Node::new(Role::Generic).attr("data-background-banner", ""))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(address: &str) -> TaskServer {
        serde_json::from_value(json!({
            "port": 5173, "address": address, "pid": 10, "pgid": 10, "command": "node vite",
            "since": "2026-11-01T09:00:00.000Z", "detached": false
        }))
        .expect("a server")
    }

    // packages/client's serverUrl
    #[test]
    fn a_server_opens_here_unless_it_listens_on_every_address() {
        for (address, here, url) in [
            ("127.0.0.1", "box.lan", "http://localhost:5173"),
            ("0.0.0.0", "box.lan", "http://box.lan:5173"),
            ("::", "100.64.0.7", "http://100.64.0.7:5173"),
            ("0.0.0.0", "localhost", "http://localhost:5173"),
            ("0.0.0.0", "127.0.0.1", "http://localhost:5173"),
            ("0.0.0.0", "[::1]", "http://localhost:5173"),
            ("0.0.0.0", "", "http://localhost:5173"),
            ("::", "[fd7a::1]", "http://[fd7a::1]:5173"),
            ("::", "fd7a::1", "http://[fd7a::1]:5173"),
        ] {
            assert_eq!(
                server_url(&server(address), here),
                url,
                "{address} from {here}"
            );
        }
    }

    #[test]
    fn the_pages_hostname_is_its_servers() {
        for (url, host) in [
            ("ws://127.0.0.1:7999/api/rpc", "127.0.0.1"),
            ("wss://board.example/api/rpc", "board.example"),
            ("ws://[fd7a::1]:7999/api/rpc", "[fd7a::1]"),
        ] {
            assert_eq!(hostname(url), host);
        }
    }
}
