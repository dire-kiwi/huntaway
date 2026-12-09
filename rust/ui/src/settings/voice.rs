//! Settings → Voice input (Voice.tsx): the speech models this server can download for dictation (`speech.status`,
//! read every second while one downloads), which it has, and the one it uses; Download, Use, Remove and Cancel.

use std::time::Duration;

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*,
    px,
};
use huntaway_client::board::Board;
use huntaway_client::query::QueryOptions;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::{Value, json};

use super::SettingsPage;
use super::parts::{card, panel_heading};

/// The dictation shortcut as the composer's microphone names it (`DICTATION_KEYS`).
pub fn dictation_keys() -> &'static str {
    if huntaway_widgets::mac() {
        "⌘⇧D"
    } else {
        "Ctrl+Shift+D"
    }
}

fn size(n: f64) -> String {
    if n >= 1e9 {
        format!("{:.1} GB", n / 1e9)
    } else {
        format!("{} MB", (n / 1e6).round())
    }
}

fn languages(m: &Value) -> String {
    let l: Vec<&str> = m["languages"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if l == ["en"] {
        "English".into()
    } else if l.len() > 4 {
        format!("{} languages", l.len())
    } else {
        l.join(", ")
    }
}

impl SettingsPage {
    pub(super) fn render_voice(
        &mut self,
        board: &Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = board.local_host_id.clone();
        let fast = self.local.voice_fast;
        let state = host.as_ref().map(|h| {
            self.query(
                h,
                "speech.status",
                Value::Null,
                QueryOptions {
                    refresh: fast.then_some(Duration::from_secs(1)),
                    ..Default::default()
                },
                cx,
            )
        });
        let st = state
            .as_ref()
            .and_then(|s| s.value.clone())
            .and_then(Result::ok);
        let read_err = state
            .as_ref()
            .and_then(|s| s.value.clone())
            .and_then(|r| r.err())
            .map(|e| e.to_string());
        let downloading = st
            .as_ref()
            .map(|s| s["downloading"].clone())
            .filter(|d| !d.is_null());
        if downloading.is_some() != fast {
            self.local.voice_fast = downloading.is_some();
            self.draw_again(cx);
        }
        let action = self.action("voice");
        let err = action.error.clone().or(read_err);
        let busy = action
            .busy
            .then(|| self.local.voice_doing.clone())
            .flatten();
        let heading = panel_heading(
            "Voice input",
            Some(
                format!(
                    "Dictate into a message with the microphone beside it, or {} in the field. It's transcribed on \
                     this server, with a model it downloads.",
                    dictation_keys()
                )
                .into(),
            ),
            Some(vec![
                div()
                    .child(huntaway_a11y::text(format!(
                        "Press {} once to start and again to finish, or hold it down while you speak; Esc cancels. A \
                         recording can be up to five minutes. Nothing you say leaves this server: the models come \
                         from Hugging Face (transcribe.cpp's builds, as T3 Code uses), and once one is downloaded, \
                         dictation works offline. The model is loaded the first time you dictate, and let go after \
                         ten minutes without.",
                        dictation_keys()
                    )))
                    .into_any_element(),
            ]),
            false,
            vec![],
        );
        let (Some(st), Some(host)) = (st, host) else {
            return div()
                .child(heading)
                .children(err.map(|e| {
                    div()
                        .mt(px(16.))
                        .text_px(12.5)
                        .text_color(tw::red_400())
                        .child(huntaway_a11y::text(e))
                }))
                .into_any_element();
        };
        let unsupported = st["unsupported"].as_str().map(String::from);
        let models = st["models"].as_array().cloned().unwrap_or_default();
        let active = st["active"].as_str().map(String::from);
        let this = cx.entity().downgrade();
        let rows = models.iter().enumerate().map(|(i, m)| {
            let id = m["id"].as_str().unwrap_or_default().to_string();
            let name = m["name"].as_str().unwrap_or_default().to_string();
            let is_active = active.as_deref() == Some(&id);
            let mine = downloading.as_ref().filter(|d| d["model"].as_str() == Some(&id)).cloned();
            let msize = m["size"].as_f64().unwrap_or(0.);
            let act = |what: String, method: &'static str, payload: Value| {
                let (this, host) = (this.clone(), host.clone());
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                    let _ = this.update(cx, |p, cx| {
                        p.local.voice_doing = Some(what.clone());
                        p.mutate("voice", &host, method, payload.clone(), |_, _, _| {}, cx);
                    });
                }
            };
            let buttons: AnyElement = if mine.is_some() {
                Button::new(SharedString::from(format!("cancel-{id}")))
                    .small()
                    .ghost()
                    .disabled(busy.is_some())
                    .label("Cancel")
                    .on_click(act("cancel".into(), "speech.cancel", Value::Null))
                    .into_any_element()
            } else if m["installed"].as_bool() == Some(true) {
                let (this, host, mid, mname) = (this.clone(), host.clone(), id.clone(), name.clone());
                div()
                    .flex()
                    .gap(px(6.))
                    .when(!is_active, |d| {
                        d.child(
                            Button::new(SharedString::from(format!("use-{id}")))
                                .small()
                                .disabled(busy.is_some())
                                .label("Use")
                                .on_click(act(format!("use {id}"), "speech.select", json!({"model": id}))),
                        )
                    })
                    .child(
                        Button::new(SharedString::from(format!("remove-{id}")))
                            .small()
                            .ghost()
                            .disabled(busy.is_some())
                            .label("Remove")
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |p, cx| {
                                    p.local.voice_doing = Some(format!("remove {mid}"));
                                    p.ask(
                                        "Remove the model",
                                        format!(
                                            "Delete {mname} ({}) from this server? You can download it again.",
                                            size(msize)
                                        ),
                                        "Remove",
                                        true,
                                        host.clone(),
                                        "speech.remove",
                                        json!({"model": mid}),
                                        cx,
                                    )
                                });
                            }),
                    )
                    .into_any_element()
            } else {
                let downloading_this = busy.as_deref() == Some(&format!("download {id}"));
                Button::new(SharedString::from(format!("download-{id}")))
                    .small()
                    .disabled(busy.is_some() || downloading.is_some())
                    .when(downloading_this, |b| b.child(huntaway_widgets::loading::spinner(12., theme::fg())))
                    .label("Download")
                    .on_click(act(format!("download {id}"), "speech.download", json!({"model": id})))
                    .into_any_element()
            };
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .p(px(12.))
                .when(i > 0, |d| d.border_t_1().border_color(theme::line()))
                .size_full()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_x(px(8.))
                                .text_px(13.)
                                .text_color(theme::fg())
                                .child(huntaway_a11y::text(name.clone()))
                                .when(m["recommended"].as_bool() == Some(true), |d| {
                                    d.child(
                                        div()
                                            .rounded(px(4.))
                                            .bg(theme::alpha(theme::accent(), 0.15))
                                            .px(px(6.))
                                            .text_px(10.5)
                                            .line_height(px(15.75))
                                            .text_color(theme::accent())
                                            .child(huntaway_a11y::text("Recommended")),
                                    )
                                })
                                .when(is_active, |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .text_px(11.5)
                                            .text_color(tw::green_400())
                                            .child(huntaway_widgets::icon(Icon::Check, 12., tw::green_400()))
                                            .child(huntaway_a11y::text("In use")),
                                    )
                                }),
                        )
                        .child(div().child(huntaway_a11y::text(format!(
                            "{} · {} · {}",
                            m["description"].as_str().unwrap_or_default(),
                            languages(m),
                            size(msize)
                        ))))
                        .children(mine.map(|d| {
                            let (received, total) = (
                                d["received"].as_f64().unwrap_or(0.),
                                d["total"].as_f64().unwrap_or(0.),
                            );
                            let label = if d["phase"].as_str() == Some("downloading") {
                                format!("Downloading… {} of {}", size(received), size(total))
                            } else {
                                "Checking the download…".into()
                            };
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .pt(px(4.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .text_color(theme::fg())
                                        .child(huntaway_widgets::loading::spinner(12., theme::accent()))
                                        .child(huntaway_a11y::text(label)),
                                )
                                .child(
                                    div().h(px(4.)).overflow_hidden().rounded(px(4.)).bg(theme::line()).child(
                                        div()
                                            .h_full()
                                            .bg(theme::accent())
                                            .w(gpui::relative((received / total.max(1.)) as f32)),
                                    ),
                                )
                        })),
                )
                .when(unsupported.is_none(), |d| {
                    d.child(div().flex().flex_none().items_center().gap(px(6.)).child(buttons))
                })
        });
        let failed = st["failed"].clone();
        div()
            .child(heading)
            .child(
                div()
                    .mt(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .text_px(12.5)
                    .text_color(theme::muted())
                    .children(unsupported.as_ref().map(|u| {
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme::line())
                            .p(px(12.))
                            .child(huntaway_a11y::text(format!(
                                "This server can't transcribe: {u}."
                            )))
                    }))
                    .children(err.map(|e| {
                        div()
                            .text_color(tw::red_400())
                            .child(huntaway_a11y::text(e))
                    }))
                    .when(failed.is_object(), |d| {
                        let model = failed["model"].as_str().unwrap_or_default();
                        let name = models
                            .iter()
                            .find(|m| m["id"].as_str() == Some(model))
                            .and_then(|m| m["name"].as_str())
                            .unwrap_or(model);
                        d.child(
                            div()
                                .rounded(px(4.))
                                .bg(theme::alpha(tw::red_500(), 0.1))
                                .p(px(8.))
                                .mono()
                                .text_px(11.5)
                                .text_color(tw::red_300())
                                .child(huntaway_a11y::text(format!(
                                    "Downloading {name} failed: {}",
                                    failed["reason"].as_str().unwrap_or_default()
                                ))),
                        )
                    })
                    // `divide-y` rows of a 13px line and a 12.5px one in `p-3`: 64.25px (65.25 with the line
                    // between), placed where Chromium snaps them; a download's progress makes its row taller.
                    .child(card().map(|c| {
                        // On a phone the rows' words wrap: each is as tall as they make it.
                        if downloading.is_some() || huntaway_widgets::narrow(window) {
                            c.children(rows.map(|r| r.h_auto()))
                        } else {
                            c.child(super::parts::stack_gaps(
                                0.5,
                                rows.enumerate()
                                    .map(|(i, r)| {
                                        (
                                            0.,
                                            if i == 0 { 64.25 } else { 65.25 },
                                            r.into_any_element(),
                                        )
                                    })
                                    .collect(),
                            ))
                        }
                    })),
            )
            .into_any_element()
    }
}
