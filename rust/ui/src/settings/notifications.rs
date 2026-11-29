//! Settings → Notifications (layout/Notifications.tsx, state/notify.ts): how this browser tells the user that a task
//! needs them, kept under `ia.notifications`: the mode, the events, and the count in the tab's title. The browser's
//! permission and showing notifications, and push to devices (push.ts), need the browser's APIs, which gpui_web doesn't
//! give: Push to this device shows its button only (docs/plan/rust/04-milestones.md, G5.1's notes).

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*,
    px,
};
use huntaway_widgets::controls::{Button, Checkbox, Toggle};
use huntaway_widgets::help::Help;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use serde_json::{Value, json};

use super::SettingsPage;
use super::parts::{group, help_text, panel_heading};

const KEY: &str = "ia.notifications";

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

    pub(super) fn render_notifications(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prefs = self.notify_prefs();
        let this = cx.entity().downgrade();
        let label = |text: &str| {
            div()
                .text_tw_xs()
                .medium()
                .text_color(theme::muted())
                .child(text.to_string())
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
                let this = this.clone();
                div()
                    .id(SharedString::from(format!("notify-{id}")))
                    .role(gpui::Role::RadioButton)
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
                        let _ =
                            this.update(cx, |p, cx| p.save_prefs(|s| s.mode = id.to_string(), cx));
                    })
            }));
        let events = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(prefs.mode == "off", |d| d.opacity(0.5))
            .children(EVENTS.iter().enumerate().map(|(i, (id, name, _))| {
                let this = this.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_color(theme::fg())
                    .child(
                        Checkbox::new(
                            SharedString::from(format!("notify-event-{id}")),
                            prefs.events[i],
                        )
                        .on_change(move |v, _, cx| {
                            let _ = this.update(cx, |p, cx| p.save_prefs(|s| s.events[i] = v, cx));
                        }),
                    )
                    .child(*name)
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
        let push = group(
            "Push to this device",
            Some(help_text(&[
                "The board pushes notifications to the devices that turn this on, even while it isn't open on them: a \
                 phone with the board on its home screen, say. Tapping one opens the task. Each device picks its own \
                 events, whatever the settings above, and whose permission prompts it gets.",
            ])),
            vec![
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        Button::new("push-on")
                            .small()
                            .primary()
                            .label("Turn on push for this device"),
                    )
                    .into_any_element(),
            ],
        );
        div()
            .child(panel_heading(
                "Notifications",
                Some("How this browser tells you that a task needs you. Kept in this browser.".into_any_element()),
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
                                    Help::new("help-notify-with", "Notify with").child(div().child(
                                        "A system notification, a sound, or both. The sound plays once you've \
                                         clicked or typed on the page since it loaded: browsers don't let a page play \
                                         sound before that.",
                                    )),
                                ),
                            )
                            .child(div().flex().flex_wrap().items_center().gap(px(12.)).child(modes)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div().flex().items_center().gap(px(6.)).child(label("When a task")).child(
                                    Help::new("help-when-a-task", "When a task").children(EVENTS.iter().map(
                                        |(_, name, hint)| {
                                            div()
                                                .child(
                                                    super::parts::Rich::new()
                                                        .sans(name, theme::fg())
                                                        .sans(&format!(": {hint}."), theme::muted())
                                                        .build(),
                                                )
                                                .into_any_element()
                                        },
                                    )),
                                ),
                            )
                            .child(events),
                    )
                    .child(count)
                    .child(push),
            )
            .into_any_element()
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
}
