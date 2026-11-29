//! Settings → Network access (Network.tsx): the board's URL for other machines with its token, and the phones paired
//! with it: pairing mode's PIN (`hub.devices.startPairing`, read every 2 seconds while it shows), unpairing one.

use std::time::Duration;

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*,
    px,
};
use huntaway_client::board::Board;
use huntaway_client::query::QueryOptions;
use huntaway_editor::InputStyle;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, Field};
use huntaway_widgets::help::Help;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use serde_json::{Value, json};

use super::SettingsPage;
use super::parts::{card, error_line, group, help_code, panel_heading, time_ago};

/// The PIN as it is easiest to read out: two groups of three.
fn spaced(pin: &str) -> String {
    if pin.len() == 6 {
        format!("{} {}", &pin[..3], &pin[3..])
    } else {
        pin.to_string()
    }
}

/// Seconds as m:ss.
fn clock(secs: i64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

impl SettingsPage {
    pub(super) fn render_network(
        &mut self,
        board: &Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = board.local_host_id.clone();
        let info = host.as_ref().and_then(|h| {
            self.query(h, "host.info", Value::Null, QueryOptions::default(), cx)
                .value
                .and_then(Result::ok)
        });
        // The port the page reaches its server on (`window.location.port` on the React page).
        let port = Some(self.client.server_url())
            .as_deref()
            .and_then(|u| {
                let rest = u.split("://").nth(1)?;
                let authority = rest.split('/').next()?;
                authority.rsplit_once(':').map(|(_, p)| p.to_string())
            })
            .unwrap_or_else(|| "80".into());
        let token = self.client.token().unwrap_or_default();
        let url = info
            .as_ref()
            .and_then(|i| i["hostname"].as_str())
            .map(|h| format!("http://{h}:{port}/?token={token}"))
            .unwrap_or_default();
        let shown = if self.local.reveal {
            url.clone()
        } else {
            match url.find("token=") {
                Some(i) => format!("{}token=••••••••", &url[..i]),
                None => url.clone(),
            }
        };
        let input = self.input("network-url", window, cx, |i| {
            let mut style = InputStyle::field();
            style.font_family = theme::MONO.into();
            i.with_style(style).with_read_only(true)
        });
        input.update(cx, |i, cx| {
            if i.text() != shown {
                i.set_text(&shown, cx)
            }
        });
        let this = cx.entity().downgrade();
        let copy = url.clone();
        let reveal = self.local.reveal;
        div()
            .child(panel_heading(
                "Network access",
                Some(
                    "Open the board from another machine. The token in its URL grants full control, so share it only \
                     over a trusted network."
                        .into(),
                ),
                None,
                false,
                vec![],
            ))
            .child(
                div()
                    .mt(px(20.))
                    .child(
                        Field::new("This board's URL")
                            .help(Help::new("help-board-url", "This board's URL").child(help_code(&[
                                (false, "The server listens on all interfaces by default ("),
                                (true, "--host"),
                                (false, " / "),
                                (true, "HUNTAWAY_HOST"),
                                (
                                    false,
                                    " to change). Whoever has the token can do anything on the board, including \
                                     running agents: share it only over a trusted network such as a VPN or Tailscale.",
                                ),
                            ])))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(div().flex_1().min_w_0().child(input))
                                    .child(
                                        Button::new("reveal-token")
                                            .small()
                                            .label(if reveal { "Hide" } else { "Reveal" })
                                            .on_click({
                                                let this = this.clone();
                                                move |_, _, cx| {
                                                    let _ = this.update(cx, |p, cx| {
                                                        p.local.reveal = !p.local.reveal;
                                                        cx.notify();
                                                    });
                                                }
                                            }),
                                    )
                                    .child(Button::new("copy-url").small().label("Copy").on_click(
                                        move |_, _, cx| {
                                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))
                                        },
                                    )),
                            ),
                    )
                    .children(host.map(|h| self.render_devices(&h, window, cx))),
            )
            .into_any_element()
    }

    /// The phones paired with this board, and pairing one (`PairedDevices`).
    fn render_devices(
        &mut self,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // While a PIN shows, the list is read every 2 seconds so the phone that pairs shows up.
        let polling = self.local.pairing_shown;
        let state = self.query(
            host,
            "hub.devices.list",
            Value::Null,
            QueryOptions {
                refresh: polling.then_some(Duration::from_secs(2)),
                ..Default::default()
            },
            cx,
        );
        let list = state.value.clone().and_then(Result::ok);
        if let Some(l) = &list {
            let showing = !l["pairing"].is_null();
            if showing != self.local.pairing_shown {
                self.local.pairing_shown = showing;
                cx.notify();
            }
        }
        let (start, stop, revoke) = (
            self.action("pair-start"),
            self.action("pair-stop"),
            self.action("pair-revoke"),
        );
        let error = start.error.or(stop.error).or(revoke.error);
        let this = cx.entity().downgrade();
        let host_s = host.to_string();
        let begin = {
            let (this, host) = (this.clone(), host_s.clone());
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    p.mutate(
                        "pair-start",
                        &host,
                        "hub.devices.startPairing",
                        Value::Null,
                        |_, _, _| {},
                        cx,
                    )
                });
            }
        };
        let mut children: Vec<AnyElement> = Vec::new();
        match &list {
            None => children
                .push(huntaway_widgets::loading::spinner(14., theme::muted()).into_any_element()),
            Some(l) => {
                let mut inner = div().flex().flex_col().gap(px(12.));
                if l["pairing"].is_null() {
                    inner = inner.child(
                        div().flex().child(
                            Button::new("pair-phone")
                                .disabled(start.busy)
                                .icon(Icon::Smartphone, 13.)
                                .label("Pair a phone")
                                .on_click(begin.clone()),
                        ),
                    );
                } else {
                    let p = &l["pairing"];
                    let expires = p["expires_at"]
                        .as_str()
                        .and_then(crate::data::parse_time)
                        .unwrap_or(0);
                    let left = ((expires - huntaway_widgets::time::now_ms()) / 1000).max(0);
                    let tries = p["tries_left"].as_i64().unwrap_or(0);
                    let busy = start.busy || stop.busy;
                    let (this2, host2) = (this.clone(), host_s.clone());
                    inner =
                        inner.child(
                            div()
                                .rounded(px(12.))
                                .border_1()
                                .border_color(theme::alpha(theme::accent(), 0.4))
                                .bg(theme::alpha(theme::accent(), 0.05))
                                .px(px(16.))
                                .py(px(12.))
                                .child(div().text_px(12.5).text_color(theme::muted()).child(
                                    huntaway_a11y::text("In the Huntaway app, pick this board and type the PIN:"),
                                ))
                                .child(
                                    div()
                                        .mt(px(4.))
                                        .mono()
                                        .text_px(28.)
                                        .semibold()
                                        .text_color(theme::fg())
                                        .child(spaced(p["pin"].as_str().unwrap_or_default())),
                                )
                                .child(
                                    div()
                                        .mt(px(4.))
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_x(px(12.))
                                        .gap_y(px(8.))
                                        .text_px(11.5)
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(format!(
                                            "Good for {} and one phone · {tries} wrong {} left",
                                            clock(left),
                                            if tries == 1 { "try" } else { "tries" }
                                        )))
                                        .child(
                                            div()
                                                .ml_auto()
                                                .flex()
                                                .gap(px(8.))
                                                .child(
                                                    Button::new("new-pin")
                                                        .small()
                                                        .disabled(busy)
                                                        .label("New PIN")
                                                        .on_click(begin.clone()),
                                                )
                                                .child(
                                                    Button::new("stop-pairing")
                                                        .small()
                                                        .ghost()
                                                        .disabled(busy)
                                                        .label("Stop pairing")
                                                        .on_click(move |_, _, cx| {
                                                            let _ = this2.update(cx, |p, cx| {
                                                                p.mutate(
                                                                    "pair-stop",
                                                                    &host2,
                                                                    "hub.devices.stopPairing",
                                                                    Value::Null,
                                                                    |_, _, _| {},
                                                                    cx,
                                                                )
                                                            });
                                                        }),
                                                ),
                                        ),
                                ),
                        );
                }
                let devices = l["devices"].as_array().cloned().unwrap_or_default();
                if !devices.is_empty() {
                    let n = devices.len();
                    inner =
                        inner.child(card().children(devices.iter().enumerate().map(|(i, d)| {
                            let id = d["id"].as_str().unwrap_or_default().to_string();
                            let mut when = format!(
                                "paired {}",
                                time_ago(d["created_at"].as_str().unwrap_or(""))
                            );
                            if let Some(u) = d["last_used_at"].as_str() {
                                when.push_str(&format!(" · used {}", time_ago(u)));
                            }
                            let (this, host) = (this.clone(), host_s.clone());
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .px(px(16.))
                                .py(px(10.))
                                .when(i + 1 < n, |d| d.border_b_1().border_color(theme::line()))
                                .child(huntaway_widgets::icon(
                                    Icon::Smartphone,
                                    14.,
                                    theme::faint(),
                                ))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(div().truncate().text_px(13.).child(
                                            d["name"].as_str().unwrap_or_default().to_string(),
                                        ))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_px(11.5)
                                                .text_color(theme::faint())
                                                .child(huntaway_a11y::text(when)),
                                        ),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("unpair-{id}")))
                                        .small()
                                        .danger()
                                        .disabled(revoke.busy)
                                        .label("Unpair")
                                        .on_click(move |_, _, cx| {
                                            let _ = this.update(cx, |p, cx| {
                                                p.mutate(
                                                    "pair-revoke",
                                                    &host,
                                                    "hub.devices.revoke",
                                                    json!({"id": id}),
                                                    |_, _, _| {},
                                                    cx,
                                                )
                                            });
                                        }),
                                )
                        })));
                }
                children.push(inner.into_any_element());
            }
        }
        if let Some(e) = error {
            children.push(error_line(e).into_any_element());
        }
        let _ = window;
        group(
            "Phones",
            Some(vec![
                div()
                    .child(
                        "The Huntaway phone app finds this board on the same network and pairs with it by a PIN shown \
                         here. A paired phone sees the board and works its tasks (answers prompts, sends messages, \
                         starts and stops them) on this host and every host it links, but can't change settings, open \
                         terminals or link hosts. A PIN is good for 5 minutes, one phone and 5 wrong tries. Unpair a \
                         phone to cut it off at once.",
                    )
                    .into_any_element(),
            ]),
            children,
        )
        .into_any_element()
    }
}
