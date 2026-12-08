//! Settings → Hosts' dialogs (hosts/AddHost.tsx): Add host, over SSH (`hub.hosts.addSsh`, with the hub's restricted key
//! for the machine's `authorized_keys`, `hub.hosts.sshKey`) or by URL and token (`hub.hosts.add`), and Connect from
//! elsewhere (`hub.hosts.join`: the command a host that can't be reached dials in with, built from where this page
//! reaches the hub, and this host's token for another board).

use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    WeakEntity, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_editor::{InputStyle, TextInput};
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, Field};
use huntaway_widgets::modal::{Modal, modal_footer};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::{Value, json};

use super::SettingsPage;
use super::parts::{Rich, error_line};

/// A one-line field in the mono (`font-mono text-[12px]`, which Input's 13px wins over).
fn mono_field(
    window: &mut Window,
    cx: &mut App,
    text: &str,
    placeholder: &str,
    password: bool,
) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut style = InputStyle::field();
        style.font_family = theme::MONO.into();
        let i = TextInput::new(window, cx)
            .with_style(style)
            .with_text(text)
            .with_placeholder(placeholder.to_owned());
        i.with_password(password)
    })
}

/// A read-only line with Copy (and Reveal for a secret), as `CopyLine`.
fn copy_line(
    id: &str,
    value: String,
    secret: bool,
    shown: bool,
    on_reveal: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    let text = if shown {
        value.clone()
    } else {
        "•".repeat(24)
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(32.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line())
                .bg(theme::panel())
                .px(px(10.))
                .mono()
                .text_px(11.5)
                .truncate()
                .child(text.clone())
                .a11y(Node::new(Role::TextBox).value(text)),
        )
        .when(secret, |d| {
            d.child(
                Button::new(SharedString::from(format!("{id}-reveal")))
                    .small()
                    .label(if shown { "Hide" } else { "Reveal" })
                    .on_click(move |_, _, cx| on_reveal(cx)),
            )
        })
        .child(
            Button::new(SharedString::from(format!("{id}-copy")))
                .small()
                .icon(Icon::Copy, 12.)
                .label("Copy")
                .on_click(move |_, _, cx| crate::clipboard::copy_text(cx, &value)),
        )
}

/// The page's dialog closed.
fn close(page: &WeakEntity<SettingsPage>, cx: &mut App) {
    let _ = page.update(cx, |p, cx| {
        p.dialog = None;
        cx.notify();
    });
}

/// Add a host (`AddHostModal`): over SSH, or by URL and token.
pub struct AddHostForm {
    client: huntaway_client::Client,
    page: WeakEntity<SettingsPage>,
    url_tab: bool,
    target: Entity<TextInput>,
    ssh_port: Entity<TextInput>,
    bin: Entity<TextInput>,
    port: Entity<TextInput>,
    url: Entity<TextInput>,
    token: Entity<TextInput>,
    key: Option<Result<String, String>>,
    busy: bool,
    error: Option<String>,
}

impl AddHostForm {
    pub fn new(
        client: huntaway_client::Client,
        page: WeakEntity<SettingsPage>,
        url: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let target = mono_field(window, cx, "", "user@host", false);
        let ssh_port = mono_field(window, cx, "22", "", false);
        let bin = mono_field(
            window,
            cx,
            "",
            "/home/you/huntaway/apps/server/bin/huntaway",
            false,
        );
        let port = mono_field(window, cx, "7879", "", false);
        let url_input = mono_field(
            window,
            cx,
            url.as_deref().unwrap_or("http://"),
            "http://buildbox:7879",
            false,
        );
        let token = mono_field(window, cx, "", "", true);
        for i in [&target, &ssh_port, &bin, &port, &url_input, &token] {
            cx.observe(i, |_, _, cx| cx.notify()).detach();
        }
        let url_tab = url.is_some();
        // The token is what's left to give for a host found nearby; the SSH target on its own.
        if url_tab {
            token.update(cx, |i, cx| i.focus(window, cx));
        } else {
            target.update(cx, |i, cx| i.focus(window, cx));
        }
        let key_client = client.clone();
        cx.spawn(async move |this, cx| {
            let r = key_client.call_hub("hub.hosts.sshKey", Value::Null).await;
            let _ = this.update(cx, |f, cx| {
                f.key = Some(
                    r.map(|v| v["public_key"].as_str().unwrap_or_default().to_string())
                        .map_err(|e| e.to_string()),
                );
                cx.notify();
            });
        })
        .detach();
        AddHostForm {
            client,
            page,
            url_tab,
            target,
            ssh_port,
            bin,
            port,
            url: url_input,
            token,
            key: None,
            busy: false,
            error: None,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let payload = if self.url_tab {
            let (url, token) = (
                self.url.read(cx).text().trim().to_string(),
                self.token.read(cx).text().trim().to_string(),
            );
            if token.is_empty() || self.url.read(cx).text().len() < 10 {
                return;
            }
            ("hub.hosts.add", json!({"url": url, "token": token}))
        } else {
            let target = self.target.read(cx).text().trim().to_string();
            if !target.contains('@') {
                return;
            }
            let num = |i: &Entity<TextInput>, d: u64| {
                i.read(cx)
                    .text()
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n > 0)
                    .unwrap_or(d)
            };
            (
                "hub.hosts.addSsh",
                json!({"target": target, "ssh_port": num(&self.ssh_port, 22), "remote_port": num(&self.port, 7879)}),
            )
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let hub = client.local_host_id().get();
            let r = match hub {
                Some(h) => client.mutate(&h, payload.0, payload.1).await,
                None => client.call_hub(payload.0, payload.1).await,
            };
            let _ = this.update(cx, |f, cx| {
                f.busy = false;
                match r {
                    Ok(_) => close(&f.page, cx),
                    Err(e) => f.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for AddHostForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let page = self.page.clone();
        let tab = |label: &'static str, url: bool, on: bool| {
            let this = this.clone();
            div()
                .id(SharedString::from(format!("add-host-{label}")))
                .map(huntaway_widgets::focus::button)
                .flex_1()
                .flex()
                .justify_center()
                .rounded(px(6.))
                .px(px(8.))
                .py(px(4.))
                .map(|d| {
                    if on {
                        d.bg(theme::raised()).text_color(theme::fg())
                    } else {
                        d.text_color(theme::muted())
                            .hover(|s| s.text_color(theme::fg()))
                    }
                })
                .child(label)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |f, cx| {
                        f.url_tab = url;
                        f.error = None;
                        if url {
                            f.url.update(cx, |i, cx| i.focus(window, cx));
                        } else {
                            f.target.update(cx, |i, cx| i.focus(window, cx));
                        }
                        cx.notify();
                    });
                })
                .a11y(Node::new(Role::Button).text(label))
        };
        let tabs = div()
            .mb(px(16.))
            .flex()
            .gap(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .p(px(2.))
            .text_px(12.5)
            .child(tab("Over SSH", false, !self.url_tab))
            .child(tab("By URL and token", true, self.url_tab));
        let cancel = {
            let page = page.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| close(&page, cx)
        };
        let submit = {
            let this = this.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |f, cx| f.submit(cx));
            }
        };
        let body = if self.url_tab {
            let url_text = self.url.read(cx).text();
            let ok = !self.token.read(cx).text().trim().is_empty() && url_text.len() >= 10;
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(
                    div().text_px(12.5).text_color(theme::muted()).child(
                        Rich::new()
                            .sans("For a host that's already running and reachable from this board, e.g. over Tailscale. Get its token with ", theme::muted())
                            .mono("huntaway token", theme::fg())
                            .sans(" on that machine.", theme::muted())
                            .build(),
                    ),
                )
                .child(Field::new("URL").child(self.url.clone()))
                .child(Field::new("Token").child(self.token.clone()))
                .child(
                    modal_footer()
                        .gap(px(16.))
                        .children(self.error.clone().map(error_line))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(Button::new("add-host-cancel").ghost().label("Cancel").on_click(cancel))
                                .child(
                                    Button::new("add-host-submit")
                                        .primary()
                                        .disabled(self.busy || !ok)
                                        .label("Add host")
                                        .on_click(submit),
                                ),
                        ),
                )
        } else {
            let p = self
                .port
                .read(cx)
                .text()
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|n| *n > 0)
                .unwrap_or(7879);
            let bin = self.bin.read(cx).text();
            let bin = if bin.trim().is_empty() {
                "/path/to/huntaway".to_string()
            } else {
                bin.trim().to_string()
            };
            let key = self.key.clone().and_then(Result::ok);
            let key_error = self.key.clone().and_then(Result::err);
            let line = match &key {
                Some(k) => format!(
                    "restrict,port-forwarding,permitopen=\"127.0.0.1:{p}\",command=\"{bin} ssh-host --port {p}\" {k}"
                ),
                None => "…".into(),
            };
            let ok = self.target.read(cx).text().contains('@');
            let pair = |a: AnyField, b: AnyField| {
                div()
                    .flex()
                    .gap(px(12.))
                    .child(div().flex_1().min_w_0().child(a))
                    .child(div().w(px(90.)).child(b))
            };
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(
                    div().text_px(12.5).text_color(theme::muted()).child(
                        Rich::new()
                            .sans("This board connects to ", theme::muted())
                            .mono("huntaway", theme::fg())
                            .sans(
                                " running on the machine through an SSH tunnel. The host only listens on that machine's localhost, and its agents keep running if the connection drops.",
                                theme::muted(),
                            )
                            .build(),
                    ),
                )
                .child(pair(
                    Field::new("SSH target").child(self.target.clone()),
                    Field::new("SSH port").child(self.ssh_port.clone()),
                ))
                .child(pair(
                    Field::new("huntaway on that machine")
                        .hint(huntaway_a11y::text("Absolute path: a release's huntaway, or apps/server/bin/huntaway in a checkout that has built ia-shim."))
                        .child(self.bin.clone()),
                    Field::new("Host port").child(self.port.clone()),
                ))
                .child(
                    Field::new("Start the host on that machine")
                        .hint(huntaway_a11y::text("On Linux, this runs it as a user systemd service, started at boot (its page here can install one later too). Elsewhere, keep huntaway serve --host 127.0.0.1 running."))
                        .child(copy_line("start", format!("{bin} install-service --host 127.0.0.1 --port {p}"), false, true, |_| {})),
                )
                .child(
                    Field::new("Add this line to ~/.ssh/authorized_keys on that machine")
                        .hint(huntaway_a11y::text("The key can only run huntaway ssh-host and forward to the host's port."))
                        .child(copy_line("key", line, false, true, |_| {})),
                )
                .child(
                    modal_footer()
                        .gap(px(16.))
                        .children(self.error.clone().or(key_error).map(|e| {
                            div()
                                .rounded(px(4.))
                                .bg(theme::alpha(tw::red_500(), 0.1))
                                .p(px(8.))
                                .text_px(12.)
                                .text_color(tw::red_300())
                                .child(huntaway_a11y::text(e))
                        }))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(Button::new("add-ssh-cancel").ghost().label("Cancel").on_click(cancel))
                                .child(
                                    Button::new("add-ssh-submit")
                                        .primary()
                                        .disabled(self.busy || !ok)
                                        .label(if self.busy { "Connecting…" } else { "Connect" })
                                        .on_click(submit),
                                ),
                        ),
                )
        };
        Modal::new("add-host", "Add a host", move |_, cx| close(&page, cx))
            .max_width(672.)
            .on_submit({
                let this = this.clone();
                move |_, cx| {
                    let _ = this.update(cx, |f, cx| f.submit(cx));
                }
            })
            .child(div().child(tabs).child(body))
    }
}

type AnyField = Field;

/// Connect from elsewhere (`JoinModal`): what a host that can't be reached directly runs, and this host's token.
pub struct JoinForm {
    page: WeakEntity<SettingsPage>,
    info: Option<Result<Value, String>>,
    reveal: bool,
}

impl JoinForm {
    pub fn new(
        client: huntaway_client::Client,
        page: WeakEntity<SettingsPage>,
        cx: &mut Context<Self>,
    ) -> Self {
        // The hub builds the command from where this page reaches it.
        let url = client.server_url().trim_end_matches('/').to_string();
        cx.spawn(async move |this, cx| {
            let r = client.call_hub("hub.hosts.join", json!({"url": url})).await;
            let _ = this.update(cx, |f, cx| {
                f.info = Some(r.map_err(|e| e.to_string()));
                cx.notify();
            });
        })
        .detach();
        JoinForm {
            page,
            info: None,
            reveal: false,
        }
    }
}

impl Render for JoinForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page.clone();
        let info = self.info.clone().and_then(Result::ok);
        let err = self.info.clone().and_then(Result::err);
        let this = cx.entity().downgrade();
        let heading = |t: &'static str| {
            div()
                .medium()
                .text_color(theme::fg())
                .child(huntaway_a11y::text(t))
        };
        Modal::new("join", "Connect hosts and boards", move |_, cx| close(&page, cx))
            .max_width(672.)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .text_px(12.5)
                    .text_color(theme::muted())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(heading("A host that can't be reached directly"))
                            .child(huntaway_a11y::text("Run this on it. It dials out to this board, so it needs no open ports. Swap in an address it can reach this machine on."))
                            .child(copy_line(
                                "join-command",
                                info.as_ref().and_then(|i| i["command"].as_str()).unwrap_or("…").to_string(),
                                false,
                                true,
                                |_| {},
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(heading("Another board using this host"))
                            .child(huntaway_a11y::text("In that board's Settings → Hosts → Add host, enter this machine's URL and token:"))
                            .child(copy_line(
                                "join-token",
                                info.as_ref().and_then(|i| i["host_token"].as_str()).unwrap_or("…").to_string(),
                                true,
                                self.reveal,
                                move |cx| {
                                    let _ = this.update(cx, |f, cx| {
                                        f.reveal = !f.reveal;
                                        cx.notify();
                                    });
                                },
                            )),
                    )
                    .children(err.map(error_line))
                    .child(div().text_color(theme::faint()).child(huntaway_a11y::text(
                        "These tokens give full control of agents on this machine; share them only over a trusted network.",
                    ))),
            )
    }
}
