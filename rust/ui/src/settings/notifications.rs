//! Settings → Notifications (layout/Notifications.tsx, state/notify.ts): how this browser tells the user that a task
//! needs them, kept under `ia.notifications`: the mode, the events, and the count in the tab's title; where the
//! browser's permission stands; and push to devices (`PushPanel`): this browser's subscription and the board's other
//! devices (`hub.push.*`), each with its own events. The browser's side is [`crate::push`]'s `PushHost`, which the
//! web build sets; natively there is none, and the page says this browser can't have either.

use std::collections::HashMap;
use std::rc::Rc;

use futures::future::LocalBoxFuture;
use gpui::{
    AnyElement, Context, Hsla, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px,
};
use huntaway_client::query::QueryOptions;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, Checkbox, IconButton, Toggle};
use huntaway_widgets::help::Help;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw, white};
use serde_json::{Value, json};

use super::SettingsPage;
use super::parts::{Rich, group, help_text, panel_heading, time_ago};
use crate::push::{self, Permission, PushHost, Support};

pub const KEY: &str = "ia.notifications";

pub const MODES: [(&str, &str); 4] = [
    ("off", "Off"),
    ("notify", "Notifications"),
    ("sound", "Sound"),
    ("both", "Both"),
];

/// `NOTIFY_EVENTS`: id, label, hint.
pub const EVENTS: [(&str, &str, &str); 4] = [
    (
        "attention",
        "Needs attention",
        "Its agent asks a question or for permission, or its run fails",
    ),
    (
        "review",
        "Ready to review",
        "In review, once its automatic review passes (or with none to wait for)",
    ),
    ("merge", "Ready for merge", "Moved to Ready for merge"),
    ("done", "Done", "Merged, or moved to Done"),
];

/// `ASSISTANT_PUSH_EVENTS`: the assistant's events a device can be pushed, besides the board's.
pub const ASSISTANT_EVENTS: [(&str, &str, &str); 2] = [
    ("replies", "Assistant's replies", "It finished a reply"),
    (
        "reports",
        "Routine reports",
        "What its routines post: its first line",
    ),
];

/// `PUSH_PROMPTS`: whose permission prompts a device gets.
pub const PROMPTS: [(&str, &str); 3] = [
    ("off", "None"),
    ("assistant", "The assistant's"),
    ("all", "Every task's"),
];

/// This browser's notification settings (`NotifySettings`).
#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub mode: String,
    pub events: [bool; 4],
    pub count: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            mode: "off".into(),
            events: [true, true, false, false],
            count: true,
        }
    }
}

impl Prefs {
    /// What's kept, each field read on its own (one that doesn't read is the default).
    pub fn parse(raw: Option<&str>) -> Prefs {
        let mut p = Prefs::default();
        let Some(v) = raw.and_then(|r| serde_json::from_str::<Value>(r).ok()) else {
            return p;
        };
        if let Some(m) = v["mode"]
            .as_str()
            .filter(|m| MODES.iter().any(|(id, _)| id == m))
        {
            p.mode = m.into();
        }
        if v["events"].is_object() {
            for (i, (id, _, _)) in EVENTS.iter().enumerate() {
                if let Some(b) = v["events"][id].as_bool() {
                    p.events[i] = b;
                }
            }
        }
        if let Some(c) = v["count"].as_bool() {
            p.count = c;
        }
        p
    }

    pub fn to_json(&self) -> String {
        json!({
            "mode": self.mode,
            "events": {"attention": self.events[0], "review": self.events[1], "merge": self.events[2], "done": self.events[3]},
            "count": self.count,
        })
        .to_string()
    }
}

/// `showsNotifications`.
pub fn shows_notifications(mode: &str) -> bool {
    mode == "notify" || mode == "both"
}

/// `playsSound`.
pub fn plays_sound(mode: &str) -> bool {
    mode == "sound" || mode == "both"
}

/// The push panel's state while the page is open (`PushPanel`'s).
#[derive(Default)]
pub struct PushState {
    /// This browser's subscription's endpoint as last read (None until read; read again after each change).
    pub endpoint: Option<Result<Option<String>, String>>,
    pub reading: bool,
    /// A change is running.
    pub busy: bool,
    /// Why the last change failed.
    pub error: Option<String>,
    /// The device just sent a test.
    pub tested: Option<String>,
    /// A device's events as just picked, shown until the devices are read again: (the events they were picked over,
    /// the picked).
    pub edited: HashMap<String, (Value, Value)>,
    /// Following the browser's permission (its site settings can change it).
    pub watching: Option<gpui::Task<()>>,
}

/// Where the browser's permission stands (`PERMISSION_NOTES`): plain text, and the host name and commands in mono.
fn permission_note(permission: Permission, hostname: &str, color: Hsla) -> AnyElement {
    let r = Rich::new();
    let r = match permission {
        Permission::Granted => r.sans("This browser shows the board's notifications.", color),
        Permission::Default => r.sans(
            "This browser hasn't been allowed to show the board's notifications yet.",
            color,
        ),
        Permission::Denied => r.sans(
            "This browser blocks the board's notifications. Allow them in its settings for this site (from the icon \
             beside the address), then reload.",
            color,
        ),
        Permission::Insecure => r
            .sans(
                "Notifications can't work here: browsers only show them for secure pages, on HTTPS or localhost, and \
                 this page is plain HTTP on ",
                color,
            )
            .mono(hostname, color)
            .sans(
                ". Open the board on localhost (through an SSH tunnel, say), over HTTPS (such as ",
                color,
            )
            .mono("tailscale serve", color)
            .sans(
                ") or in the desktop app. The sound and the count still work.",
                color,
            ),
        Permission::Unsupported => r.sans(
            "This browser doesn't support notifications. The sound and the count still work.",
            color,
        ),
        Permission::Preview => r.sans(
            "This board is a preview (it signs in any browser that opens it), so it doesn't show system \
             notifications. The sound and the count still work.",
            color,
        ),
    };
    r.para(12.5, 18.75).into_any_element()
}

/// Why this browser can't have push (`PushNote`).
fn push_note(support: Support, hostname: &str, color: Hsla) -> AnyElement {
    let r = Rich::new();
    let r = match support {
        Support::Insecure => r
            .sans(
                "Push needs the board on HTTPS, and this page is plain HTTP on ",
                color,
            )
            .mono(hostname, color)
            .sans(
                ". Serve the board over HTTPS at an address the device can reach, such as with ",
                color,
            )
            .mono("tailscale serve", color)
            .sans(
                " (see Push notifications on a phone in the guide), and open it there.",
                color,
            ),
        Support::Install => r.sans(
            "On an iPhone or iPad, push works for the board on the Home Screen: tap Share, then Add to Home Screen, \
             open Huntaway from there, sign in with the board's token, and turn push on here.",
            color,
        ),
        _ => r.sans("This browser can't receive push notifications.", color),
    };
    r.para(12.5, 18.75).into_any_element()
}

/// What each of `events` is, for the ? beside their checkboxes.
fn events_help(events: &[(&str, &str, &str)]) -> Vec<AnyElement> {
    events
        .iter()
        .map(|(_, name, hint)| {
            div()
                .child(
                    Rich::new()
                        .sans(name, theme::fg())
                        .sans(&format!(": {hint}."), theme::muted())
                        .build(),
                )
                .into_any_element()
        })
        .collect()
}

/// A checkbox with its label (`<label className="flex items-center gap-2.5 text-fg">`).
fn checkbox_row(
    id: impl Into<SharedString>,
    label: &str,
    checked: bool,
    on_change: impl Fn(bool, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    // A `<label>` round its checkbox: a press anywhere on it toggles the box, which its words name.
    div()
        .id(SharedString::from(format!("{id}-label")))
        .relative()
        .child(huntaway_a11y::open(huntaway_a11y::Node::new(
            huntaway_a11y::Role::Label,
        )))
        .flex()
        .items_center()
        .gap(px(10.))
        .text_color(theme::fg())
        .on_click(move |_, w, cx| on_change(!checked, w, cx))
        .child(Checkbox::new(id, checked))
        .child(huntaway_a11y::text(label.to_string()))
}

impl SettingsPage {
    fn notify_prefs(&self) -> Prefs {
        Prefs::parse(self.store.as_ref().and_then(|s| s.raw(KEY)).as_deref())
    }

    fn save_prefs(&mut self, change: impl FnOnce(&mut Prefs), cx: &mut Context<Self>) {
        let mut p = self.notify_prefs();
        change(&mut p);
        if let Some(s) = &self.store {
            s.set_raw(KEY, Some(&p.to_json()));
        }
        cx.notify();
    }

    /// Asks the browser for its permission (only from a click: browsers ask from nothing else); once it's given, a
    /// mode without notifications gets them.
    fn enable_notifications(&mut self, host: Rc<dyn PushHost>, cx: &mut Context<Self>) {
        let asked = host.request_permission();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            // The browser's question can be answered with Settings left.
            if asked.await == Permission::Granted
                && let Some(store) = store
            {
                let mut p = Prefs::parse(store.raw(KEY).as_deref());
                if !shows_notifications(&p.mode) {
                    p.mode = if p.mode == "sound" { "both" } else { "notify" }.into();
                    store.set_raw(KEY, Some(&p.to_json()));
                }
            }
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Runs a change of the devices (`change`), then reads this browser's subscription again; `tested` is the device
    /// to say was sent a test once it has run.
    fn push_change(
        &mut self,
        change: LocalBoxFuture<'static, Result<(), String>>,
        tested: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let s = &mut self.local.push;
        s.error = None;
        s.tested = None;
        s.busy = true;
        cx.spawn(async move |this, cx| {
            let r = change.await;
            let _ = this.update(cx, |p, cx| {
                let s = &mut p.local.push;
                s.busy = false;
                s.endpoint = None;
                match r {
                    Ok(()) => s.tested = tested,
                    Err(e) => s.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `method` on the page's own server (`onHub`), as a change of the devices.
    fn on_hub(
        &mut self,
        method: &'static str,
        payload: Value,
    ) -> LocalBoxFuture<'static, Result<(), String>> {
        let client = self.client.clone();
        Box::pin(async move {
            let host = client.local_host_id().get().unwrap_or_default();
            client
                .mutate(&host, method, payload)
                .await
                .map(|_| ())
                .map_err(|e| push::error_text(&e))
        })
    }

    pub(super) fn render_notifications(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prefs = self.notify_prefs();
        let host = push::host(cx);
        let permission = host
            .as_ref()
            .map_or(Permission::Unsupported, |h| h.permission());
        let hostname = host.as_ref().map(|h| h.hostname()).unwrap_or_default();
        // Allowed or blocked in the browser's own site settings meanwhile.
        if let Some(h) = &host
            && self.local.push.watching.is_none()
        {
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
            h.on_permission_change(Box::new(move || {
                let _ = tx.unbounded_send(());
            }));
            self.local.push.watching = Some(cx.spawn(async move |this, cx| {
                use futures::StreamExt as _;
                while rx.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        }
        let this = cx.entity().downgrade();
        let label = |text: &str| {
            div()
                .text_tw_xs()
                .medium()
                .text_color(theme::muted())
                .child(huntaway_a11y::text(text.to_string()))
        };
        let modes = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .p(px(2.))
            .children(MODES.iter().map(|(id, name)| {
                let on = prefs.mode == *id;
                let (this, host) = (this.clone(), host.clone());
                div()
                    .id(SharedString::from(format!("notify-{id}")))
                    .role(gpui::Role::RadioButton)
                    .child(huntaway_a11y::open(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Radio)
                            .checked(on)
                            .name(*name),
                    ))
                    .rounded(px(6.))
                    .px(px(10.))
                    .py(px(4.))
                    .text_px(12.)
                    .map(|d| {
                        if on {
                            d.bg(theme::raised()).text_color(theme::fg())
                        } else {
                            d.text_color(theme::muted())
                                .hover(|s| s.text_color(theme::fg()))
                        }
                    })
                    .child(*name)
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |p, cx| {
                            p.save_prefs(|s| s.mode = id.to_string(), cx);
                            if let Some(h) = host.as_ref().filter(|_| plays_sound(id)) {
                                h.unlock_sound();
                            }
                            if let Some(h) = &host
                                && shows_notifications(id)
                                && h.permission() == Permission::Default
                            {
                                p.enable_notifications(h.clone(), cx);
                            }
                        });
                    })
            }));
        let try_it = (prefs.mode != "off").then(|| {
            let (mode, host) = (prefs.mode.clone(), host.clone());
            Button::new("notify-try")
                .small()
                .icon(Icon::Bell, 13.)
                .label("Try it")
                .disabled(!plays_sound(&prefs.mode) && permission != Permission::Granted)
                .on_click(move |_, _, _| {
                    let Some(h) = &host else { return };
                    if plays_sound(&mode) {
                        h.chime(true);
                    }
                    if shows_notifications(&mode) {
                        h.show_notification(
                            "Huntaway",
                            "Notifications are on. Tasks that need you will show like this.",
                        );
                    }
                })
        });
        // Where the browser's permission stands: state, so it stays in sight.
        let permission_box = shows_notifications(&prefs.mode).then(|| {
            let unavailable = permission.unavailable();
            let color: Hsla = if unavailable {
                tw::amber_200().into()
            } else {
                theme::muted().into()
            };
            let (this, host) = (this.clone(), host.clone());
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(px(8.))
                .px(px(12.))
                .py(px(8.))
                .bg(if unavailable {
                    theme::alpha(tw::amber_400(), 0.1)
                } else {
                    white(0.05)
                })
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(permission_note(permission, &hostname, color)),
                )
                .when(permission == Permission::Default, |d| {
                    d.child(
                        Button::new("notify-enable")
                            .small()
                            .primary()
                            .label("Enable")
                            .on_click(move |_, _, cx| {
                                if let Some(h) = &host {
                                    let h = h.clone();
                                    let _ = this.update(cx, |p, cx| p.enable_notifications(h, cx));
                                }
                            }),
                    )
                })
        });
        let events = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(prefs.mode == "off", |d| d.opacity(0.5))
            .children(EVENTS.iter().enumerate().map(|(i, (id, name, _))| {
                let this = this.clone();
                checkbox_row(
                    format!("notify-event-{id}"),
                    name,
                    prefs.events[i],
                    move |v, _, cx| {
                        let _ = this.update(cx, |p, cx| p.save_prefs(|s| s.events[i] = v, cx));
                    },
                )
            }));
        let count = {
            let this = this.clone();
            Toggle::new(
                "notify-count",
                prefs.count,
                "Count the tasks that need attention in the tab's title and icon",
            )
            .on_change(move |v, _, cx| {
                let _ = this.update(cx, |p, cx| p.save_prefs(|s| s.count = v, cx));
            })
        };
        let support = host.as_ref().map_or(Support::Unsupported, |h| h.support());
        let push = (support != Support::Desktop)
            .then(|| self.push_panel(host.clone(), support, &hostname, window, cx));
        div()
            .child(panel_heading(
                "Notifications",
                Some("How this browser tells you that a task needs you. Kept in this browser.".into()),
                Some(help_text(&[
                    "They come while the board is open in this browser. One of its tabs or windows notifies, and none \
                     do for the task open in a focused window.",
                ])),
                false,
                vec![],
            ))
            .child(
                div()
                    .mt(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .text_px(12.5)
                    .text_color(theme::muted())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div().flex().items_center().gap(px(6.)).child(label("Notify with")).child(
                                    Help::new("help-notify-with", "Notify with").child(div().child(huntaway_a11y::text(
                                        "A system notification, a sound, or both. The sound plays once you've \
                                         clicked or typed on the page since it loaded: browsers don't let a page play \
                                         sound before that.",
                                    ))),
                                ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(12.))
                                    .child(modes)
                                    .children(try_it),
                            )
                            .children(permission_box),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div().flex().items_center().gap(px(6.)).child(label("When a task")).child(
                                    Help::new("help-when-a-task", "When a task").children(events_help(&EVENTS)),
                                ),
                            )
                            .child(events),
                    )
                    .child(count)
                    .children(push),
            )
            .into_any_element()
    }

    /// Push to this device (`PushPanel`): the board sends its notifications to the devices that turn it on, even while
    /// it isn't open on them; each device picks its own events.
    fn push_panel(
        &mut self,
        host: Option<Rc<dyn PushHost>>,
        support: Support,
        hostname: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hub = self.client.board().get().local_host_id.clone();
        // The devices, read when the panel opens and again after each change (the `hub` group's mutations).
        let info = match &hub {
            Some(h) => {
                self.query(h, "hub.push.info", Value::Null, QueryOptions::default(), cx)
                    .value
            }
            None => None,
        };
        // This browser's subscription's endpoint, which tells its device from the others.
        if support == Support::Ok
            && let Some(h) = &host
            && self.local.push.endpoint.is_none()
            && !self.local.push.reading
        {
            self.local.push.reading = true;
            let current = h.current();
            cx.spawn(async move |this, cx| {
                let r = current.await.map(|s| s.map(|s| s.endpoint));
                let _ = this.update(cx, |p, cx| {
                    p.local.push.reading = false;
                    p.local.push.endpoint = Some(r);
                    cx.notify();
                });
            })
            .detach();
        }
        let endpoint = match &self.local.push.endpoint {
            Some(Ok(e)) => e.clone(),
            _ => None,
        };
        let s = &self.local.push;
        let err = s
            .error
            .clone()
            .or_else(|| match &info {
                Some(Err(e)) => Some(push::error_text(e)),
                _ => None,
            })
            .or_else(|| match &s.endpoint {
                Some(Err(e)) => Some(e.clone()),
                _ => None,
            });
        let (busy, tested) = (s.busy, s.tested.clone());
        let read: Option<Vec<Value>> = match &info {
            Some(Ok(v)) => Some(v["subscriptions"].as_array().cloned().unwrap_or_default()),
            _ => None,
        };
        // A device's events as just picked, until the devices are read again.
        let devices: Option<Vec<Value>> = read.as_ref().map(|all| {
            all.iter()
                .map(|d| {
                    let id = d["id"].as_str().unwrap_or_default();
                    match s.edited.get(id) {
                        Some((of, picked)) if *of == d["events"] => {
                            let mut d = d.clone();
                            d["events"] = picked.clone();
                            d
                        }
                        _ => d.clone(),
                    }
                })
                .collect()
        });
        let mine = devices.as_ref().and_then(|all| {
            endpoint
                .as_ref()
                .and_then(|e| all.iter().find(|d| d["endpoint"] == e.as_str()).cloned())
        });
        let others: Vec<Value> = devices
            .clone()
            .unwrap_or_default()
            .into_iter()
            .filter(|d| mine.as_ref().is_none_or(|m| m["id"] != d["id"]))
            .collect();
        let this = cx.entity().downgrade();

        let mut children: Vec<AnyElement> = Vec::new();
        if support != Support::Ok {
            children.push(
                div()
                    .rounded(px(8.))
                    .bg(theme::alpha(tw::amber_400(), 0.1))
                    .px(px(12.))
                    .py(px(8.))
                    .child(push_note(support, hostname, tw::amber_200().into()))
                    .into_any_element(),
            );
        } else if let Some(mine) = &mine {
            let id = mine["id"].as_str().unwrap_or_default().to_string();
            let name = mine["name"].as_str().unwrap_or_default().to_string();
            let test = {
                let (this, id) = (this.clone(), id.clone());
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                    let _ = this.update(cx, |p, cx| {
                        let change = p.on_hub("hub.push.test", json!({"id": id}));
                        p.push_change(change, Some(id.clone()), cx);
                    });
                }
            };
            let off = {
                let (this, host, id) = (this.clone(), host.clone(), id.clone());
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                    let Some(h) = host.clone() else { return };
                    let _ = this.update(cx, |p, cx| {
                        let Some(store) = p.store.clone() else { return };
                        let change =
                            Box::pin(push::turn_off(p.client.clone(), store, h, Some(id.clone())));
                        p.push_change(change, None, cx);
                    });
                }
            };
            children.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .rounded(px(8.))
                    .bg(white(0.05))
                    .px(px(12.))
                    .py(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div().min_w_0().flex_1().child(
                                    Rich::new()
                                        .sans("On for this device ", theme::fg())
                                        .sans(&format!("· {name}"), theme::faint())
                                        .build(),
                                ),
                            )
                            .child(
                                Button::new("push-test-mine")
                                    .small()
                                    .icon(Icon::Bell, 13.)
                                    .label("Send a test")
                                    .disabled(busy)
                                    .on_click(test),
                            )
                            .child(
                                Button::new("push-off")
                                    .small()
                                    .ghost()
                                    .label("Turn off")
                                    .disabled(busy)
                                    .on_click(off),
                            ),
                    )
                    .when(tested.as_deref() == Some(id.as_str()), |d| {
                        d.child(
                            div()
                                .text_color(tw::emerald_300())
                                .child(huntaway_a11y::text(
                                    "Sent. It should show on this device in a moment.",
                                )),
                        )
                    })
                    .child(self.device_events(mine, false, cx))
                    .into_any_element(),
            );
        } else {
            let turn_on = {
                let (this, host) = (this.clone(), host.clone());
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                    let Some(h) = host.clone() else { return };
                    // Browsers only ask for the permission from a click: asked here, answered in the change.
                    let asked = h.request_permission();
                    let _ = this.update(cx, |p, cx| {
                        let Some(store) = p.store.clone() else { return };
                        let client = p.client.clone();
                        let change = Box::pin(async move {
                            let answer = asked.await;
                            push::turn_on(client, store, h, answer).await.map(|_| ())
                        });
                        p.push_change(change, None, cx);
                    });
                }
            };
            let denied = host
                .as_ref()
                .is_some_and(|h| h.permission() == Permission::Denied);
            children.push(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        Button::new("push-on")
                            .small()
                            .primary()
                            .label("Turn on push for this device")
                            .disabled(busy || devices.is_none())
                            .on_click(turn_on),
                    )
                    .when(denied, |d| {
                        d.child(div().text_color(tw::amber_200()).child(huntaway_a11y::text(
                            "This browser blocks the board's notifications: allow them in its settings for this \
                             site first.",
                        )))
                    })
                    .into_any_element(),
            );
        }
        if let Some(e) = err {
            children.push(
                div()
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text(e))
                    .into_any_element(),
            );
        }
        if !others.is_empty() {
            let rows: Vec<AnyElement> = others
                .iter()
                .map(|d| self.other_device(d, busy, tested.as_deref(), cx))
                .collect();
            children.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_px(12.)
                            .medium()
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text("Other devices")),
                    )
                    .children(rows)
                    .into_any_element(),
            );
        }
        group(
            "Push to this device",
            Some(help_text(&[
                "The board pushes notifications to the devices that turn this on, even while it isn't open on them: a \
                 phone with the board on its home screen, say. Tapping one opens the task. Each device picks its own \
                 events, whatever the settings above, and whose permission prompts it gets.",
            ])),
            children,
        )
        .into_any_element()
    }

    /// One of the board's other devices: its name, when it was last pushed to, Test, remove, and its events.
    fn other_device(
        &mut self,
        d: &Value,
        busy: bool,
        tested: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = d["id"].as_str().unwrap_or_default().to_string();
        let name = d["name"].as_str().unwrap_or_default().to_string();
        let shown = if name.is_empty() {
            "A device".to_string()
        } else {
            name.clone()
        };
        let when = match d["last_sent_at"].as_str() {
            Some(t) => format!("last sent {}", time_ago(t)),
            None => format!(
                "added {}",
                time_ago(d["created_at"].as_str().unwrap_or_default())
            ),
        };
        let this = cx.entity().downgrade();
        let test = {
            let (this, id) = (this.clone(), id.clone());
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    let change = p.on_hub("hub.push.test", json!({"id": id}));
                    p.push_change(change, Some(id.clone()), cx);
                });
            }
        };
        let remove = {
            let (this, id) = (this.clone(), id.clone());
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    let change = p.on_hub("hub.push.unsubscribe", json!({"id": id}));
                    p.push_change(change, None, cx);
                });
            }
        };
        let them = if name.is_empty() { "it" } else { name.as_str() };
        let this_device = if name.is_empty() {
            "this device"
        } else {
            name.as_str()
        };
        div()
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line())
            .px(px(12.))
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text(shown))
                            .when(d["kind"] == "expo", |d| {
                                d.child(div().text_color(theme::faint()).child(
                                    huntaway_a11y::text(
                                        " · Huntaway app (its pushes wait for the app)",
                                    ),
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(when)),
                    )
                    .child(
                        Button::new(SharedString::from(format!("push-test-{id}")))
                            .small()
                            .ghost()
                            .label("Test")
                            .title(format!("Send {them} a test notification"))
                            .disabled(busy)
                            .on_click(test),
                    )
                    .child(
                        IconButton::new(
                            SharedString::from(format!("push-remove-{id}")),
                            Icon::X,
                            14.,
                        )
                        .title(format!("Stop pushing to {this_device}"))
                        .disabled(busy)
                        .on_click(remove),
                    ),
            )
            .when(tested == Some(id.as_str()), |el| {
                el.child(
                    div()
                        .mt(px(4.))
                        .text_color(tw::emerald_300())
                        .child(huntaway_a11y::text("Sent.")),
                )
            })
            .when_some(d["last_error"].as_str(), |el, e| {
                el.child(
                    div()
                        .mt(px(4.))
                        .text_color(tw::amber_200())
                        .child(huntaway_a11y::text(format!("The last push failed: {e}"))),
                )
            })
            .child(div().mt(px(8.)).child(self.device_events(d, true, cx)))
            .into_any_element()
    }

    /// The events a device gets by push (the board's, and the assistant's replies and reports), and whose permission
    /// prompts (`DeviceEvents`).
    fn device_events(&mut self, d: &Value, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = d["id"].as_str().unwrap_or_default().to_string();
        let name = d["name"].as_str().unwrap_or_default().to_string();
        let events = d["events"].clone();
        let this = cx.entity().downgrade();
        // Picks `events` for the device: shown at once, saved (`hub.push.update`) and read again.
        let set = {
            let (this, id) = (this.clone(), id.clone());
            Rc::new(move |picked: Value, cx: &mut gpui::App| {
                let id = id.clone();
                let _ = this.update(cx, |p, cx| {
                    let of = p
                        .client
                        .board()
                        .get()
                        .local_host_id
                        .and_then(|h| {
                            p.query(
                                &h,
                                "hub.push.info",
                                Value::Null,
                                QueryOptions::default(),
                                cx,
                            )
                            .value
                        })
                        .and_then(Result::ok)
                        .and_then(|v| {
                            v["subscriptions"]
                                .as_array()
                                .and_then(|a| a.iter().find(|d| d["id"] == id.as_str()).cloned())
                        })
                        .map(|d| d["events"].clone());
                    if let Some(of) = of {
                        p.local.push.edited.insert(id.clone(), (of, picked.clone()));
                    }
                    let change = p.on_hub("hub.push.update", json!({"id": id, "events": picked}));
                    cx.spawn(async move |this, cx| {
                        if let Err(e) = change.await {
                            let _ = this.update(cx, |p, cx| {
                                p.local.push.error = Some(e);
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                    cx.notify();
                });
            })
        };
        let boxes = EVENTS
            .iter()
            .chain(ASSISTANT_EVENTS.iter())
            .map(|(key, label, _)| {
                let (set, events) = (set.clone(), events.clone());
                checkbox_row(
                    format!("push-{id}-{key}"),
                    label,
                    events[key].as_bool() == Some(true),
                    move |v, _, cx| {
                        let mut e = events.clone();
                        e[key] = v.into();
                        set(e, cx);
                    },
                )
                .into_any_element()
            });
        let prompts = {
            let (set, events) = (set.clone(), events.clone());
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(10.))
                .gap_y(px(4.))
                .child(
                    div()
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text("Permission prompts")),
                )
                .child(
                    Select::new(
                        SharedString::from(format!("push-prompts-{id}")),
                        events["prompts"]
                            .as_str()
                            .unwrap_or("assistant")
                            .to_string(),
                        PROMPTS
                            .iter()
                            .map(|(v, l)| SelectOption::new(*v, *l))
                            .collect(),
                    )
                    .aria_label(format!(
                        "Permission prompts pushed to {}",
                        if name.is_empty() {
                            "this device"
                        } else {
                            name.as_str()
                        }
                    ))
                    .h(px(28.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme::line())
                    .bg(theme::panel())
                    .px(px(6.))
                    .text_size(px(12.))
                    .text_color(theme::fg())
                    .on_change(move |v, _, cx| {
                        let picked = if PROMPTS.iter().any(|(p, _)| *p == v.as_ref()) {
                            v.to_string()
                        } else {
                            "assistant".into()
                        };
                        let mut e = events.clone();
                        e["prompts"] = picked.into();
                        set(e, cx);
                    }),
                )
                .into_any_element()
        };
        let group = huntaway_a11y::Node::new(huntaway_a11y::Role::Group)
            .name(format!("Events pushed to {name}"));
        if compact {
            div()
                .relative()
                .child(huntaway_a11y::open(group))
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(16.))
                .gap_y(px(4.))
                .children(boxes)
                .child(prompts)
                .into_any_element()
        } else {
            let mut help = events_help(&EVENTS);
            help.extend(events_help(&ASSISTANT_EVENTS));
            help.push(
                div()
                    .child(
                        Rich::new()
                            .sans("Permission prompts", theme::fg())
                            .sans(
                                ": a push names the tool, but not what it's run with.",
                                theme::muted(),
                            )
                            .build(),
                    )
                    .into_any_element(),
            );
            div()
                .relative()
                .child(huntaway_a11y::open(group))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_tw_xs()
                                .medium()
                                .text_color(theme::muted())
                                .child(huntaway_a11y::text("Push when")),
                        )
                        .child(
                            Help::new(
                                SharedString::from(format!("help-push-when-{id}")),
                                "Push when",
                            )
                            .children(help),
                        ),
                )
                .children(boxes)
                .child(prompts)
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_read_each_field_on_its_own() {
        assert_eq!(Prefs::parse(None), Prefs::default());
        let p = Prefs::parse(Some(
            r#"{"mode":"loud","events":{"done":true},"count":false}"#,
        ));
        assert_eq!(p.mode, "off");
        assert_eq!(p.events, [true, true, false, true]);
        assert!(!p.count);
        assert_eq!(Prefs::parse(Some(&p.to_json())), p);
    }

    #[test]
    fn modes_show_and_sound_as_notify_ts_says() {
        assert!(shows_notifications("notify") && shows_notifications("both"));
        assert!(!shows_notifications("sound") && !shows_notifications("off"));
        assert!(plays_sound("sound") && plays_sound("both") && !plays_sound("notify"));
    }
}
