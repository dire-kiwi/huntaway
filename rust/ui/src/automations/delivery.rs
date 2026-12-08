//! A webhook automation's test delivery (settings/automations/TestDelivery.tsx): a delivery sent from the board, to try
//! its filters and templates. It starts from the latest delivery the automation got (`automations.runs`), and sends
//! with `automations.run` and the payload and event.

use std::rc::Rc;

use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Task, Window,
    div, px,
};
use huntaway_client::query::{Query, QueryOptions};
use huntaway_editor::{InputStyle, TextArea, TextInput};
use huntaway_protocol::contracts::{Automation, AutomationRun, AutomationRuns};
use huntaway_widgets::controls::{Button, Field, submit_keys};
use huntaway_widgets::modal::{Modal, modal_footer};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use super::run_status;

/// What the body starts as when the automation has had no delivery.
fn example() -> Value {
    json!({"action": "opened", "issue": {"number": 1, "title": "An issue", "body": "What it says", "labels": []}})
}

/// JSON as `JSON.stringify(v, null, 2)` writes it.
fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| "{}".into())
}

pub struct TestDelivery {
    host: String,
    automation: Automation,
    client: huntaway_client::Client,
    event: Option<Entity<TextInput>>,
    body: Option<Entity<TextInput>>,
    /// The latest delivery, read until it has come.
    latest: Option<Query>,
    loaded: bool,
    busy: bool,
    error: Option<String>,
    result: Option<AutomationRun>,
    on_close: Rc<dyn Fn(&mut App)>,
    _follow: Option<Task<()>>,
}

impl TestDelivery {
    pub fn new(
        client: huntaway_client::Client,
        host: String,
        automation: Automation,
        on_close: Rc<dyn Fn(&mut App)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let latest = client.query(
            &host,
            "automations.runs",
            json!({"id": automation.id}),
            QueryOptions::default(),
        );
        let state = latest.state.clone();
        let follow = cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = state.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Self {
            host,
            automation,
            client,
            event: None,
            body: None,
            latest: Some(latest),
            loaded: false,
            busy: false,
            error: None,
            result: None,
            on_close,
            _follow: Some(follow),
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (Some(event), Some(body)) = (&self.event, &self.body) else {
            return;
        };
        self.error = None;
        self.result = None;
        let event = event.read(cx).text();
        let text = body.read(cx).text();
        let Ok(payload) =
            huntaway_protocol::json_text::from_str::<Value>(if text.trim().is_empty() {
                "{}"
            } else {
                &text
            })
        else {
            self.error = Some("The body isn't valid JSON.".into());
            cx.notify();
            return;
        };
        self.busy = true;
        let (client, host, id) = (
            self.client.clone(),
            self.host.clone(),
            self.automation.id.clone(),
        );
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(
                    &host,
                    "automations.run",
                    json!({"id": id, "payload": payload, "event": event}),
                )
                .await;
            let _ = this.update(cx, |t, cx| {
                t.busy = false;
                match r {
                    Ok(v) => t.result = serde_json::from_value(v).ok(),
                    Err(e) => t.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Makes the fields once the latest delivery has been read (or couldn't be).
    fn fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loaded {
            return;
        }
        let state = self.latest.as_ref().map(|q| q.state.get());
        let Some(value) = state.and_then(|s| s.value) else {
            return;
        };
        let delivery = match &value {
            Ok(v) => serde_json::from_value::<AutomationRuns>(v.clone())
                .ok()
                .and_then(|r| r.latest_delivery),
            Err(e) => {
                self.error = Some(e.to_string());
                None
            }
        };
        let event = delivery
            .as_ref()
            .and_then(|d| d.event.clone())
            .unwrap_or_else(|| "issues".into());
        let body = pretty(delivery.as_ref().map_or(&example(), |d| &d.body));
        let mut mono = InputStyle::field();
        mono.font_family = theme::MONO.into();
        mono.font_size = px(13.);
        mono.line_height = px(19.5);
        self.event = Some(cx.new(|cx| {
            TextInput::new(window, cx)
                .with_style(mono)
                .with_text(&event)
                .with_placeholder("issues")
        }));
        let mut area = InputStyle::textarea();
        area.font_family = theme::MONO.into();
        area.font_size = px(13.);
        area.line_height = px(19.5);
        area.min_lines = 14;
        area.max_height = Some(px(19.5 * 14. + 18.));
        self.body = Some(cx.new(|cx| {
            TextArea::new(window, cx)
                .with_style(area)
                .with_text(&body)
                .with_soft_wrap(true)
        }));
        self.loaded = true;
        self.latest = None;
    }
}

impl Render for TestDelivery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fields(window, cx);
        let this = cx.entity().downgrade();
        let (close, cancel, send, submit) = (
            self.on_close.clone(),
            self.on_close.clone(),
            this.clone(),
            this,
        );
        let result = self.result.as_ref().map(|r| {
            let (status, color) = run_status(r);
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme::alpha(theme::line(), 0.7))
                .px(px(12.))
                .py(px(8.))
                .text_px(12.5)
                .child(
                    div()
                        .flex_none()
                        .text_color(color)
                        .child(huntaway_a11y::text(status)),
                )
                .children(r.task_id.as_ref().map(|_| {
                    match &r.task {
                        Some(t) => div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(format!("{} {}", t.key, t.title))),
                        None => div()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("(task deleted)")),
                    }
                }))
                .children(r.detail.clone().map(|d| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(d))
                }))
        });
        let footer = modal_footer()
            .children(self.error.clone().map(|e| {
                div()
                    .text_tw_xs()
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text(e))
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        div()
                            .mr_auto()
                            .text_px(11.5)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(format!("{} to send", submit_keys()))),
                    )
                    .child(
                        Button::new("test-close")
                            .ghost()
                            .label("Close")
                            .on_click(move |_, _, cx| cancel(cx)),
                    )
                    .child(
                        Button::new("test-send")
                            .primary()
                            .disabled(self.busy || self.body.is_none())
                            .child(icon(Icon::Play, 12., gpui::white()))
                            .label("Send test delivery")
                            .on_click(move |_, _, cx| {
                                let _ = send.update(cx, |t, cx| t.send(cx));
                            }),
                    ),
            );
        Modal::new(
            "automation-test",
            huntaway_a11y::text(format!("Test {}", self.automation.name)),
            move |_, cx| close(cx),
        )
        .max_width(672.)
        .on_submit(move |_, cx| {
            let _ = submit.update(cx, |t, cx| t.send(cx));
        })
        .footer(footer, 12.)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .text_px(12.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("Runs it now with this delivery, through its filters (but not its secret, duplicate check or coalescing), whether or not it's on. It starts from the latest delivery it got.")),
                )
                .child(Field::new("Event (X-GitHub-Event)").children(self.event.clone()))
                .child(
                    Field::new("Body")
                        .children(self.body.clone().map(|b| div().pb(px(5.65)).child(b))),
                )
                .children(result),
        )
    }
}
