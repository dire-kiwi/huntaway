//! The composer's microphone (Dictation.tsx's `Dictation` and `RecordingPill`, HE-89): its button, which goes to
//! Settings → Voice input while the host has no speech model, and while it records, the pill in its place. Ctrl+Shift+D (⌘⇧D on a Mac) starts and finishes it too.

use std::time::Duration;

use base64::Engine as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, KeyDownEvent, KeyUpEvent, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::route::{Route, href};
use huntaway_editor::Selection;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw, white};
use huntaway_widgets::{Icon, icon, tooltip};
use serde_json::json;
use web_time::Instant;

use super::{Composer, Phase, RECORDER, cannot_record, model};
use crate::settings::voice::dictation_keys;
use crate::task::model::error_text;

/// The microphone's button, or while it records, the pill with the time, the level, cancel and finish
/// (`Dictation`, `RecordingPill`). Nothing where the host can't transcribe, or before it has said whether it can.
pub fn dictation(c: &Composer, round: f32, cx: &mut Context<Composer>) -> Option<AnyElement> {
    let status = c.speech_status()?;
    if !status["unsupported"].is_null() {
        return None;
    }
    if matches!(c.phase, Phase::Recording | Phase::Starting) {
        let started = c.started_at.filter(|_| c.phase == Phase::Recording);
        let ms = started.map_or(0, |s| s.elapsed().as_millis() as i64);
        let bars = [0.6f32, 1., 0.8, 1., 0.6].map(|k| {
            let h = (c.level * k * 110.).clamp(15., 100.) / 100. * 12.;
            div().w(px(3.)).h(px(h)).rounded_full().bg(theme::accent())
        });
        let pill = div()
            .flex()
            .flex_none()
            .h(px(round))
            .items_center()
            .gap(px(8.))
            .rounded_full()
            .border_1()
            .border_color(theme::line_strong())
            .bg(theme::raised())
            .pr(px(2.))
            .pl(px(10.))
            .child(
                div()
                    .size(px(8.))
                    .flex_none()
                    .rounded_full()
                    .bg(if started.is_some() {
                        tw::red_500().into()
                    } else {
                        white(0.3)
                    }),
            )
            .child(
                div()
                    .text_px(11.)
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(model::elapsed(ms))),
            )
            .child(
                div()
                    .flex()
                    .h(px(12.))
                    .w(px(48.))
                    .items_center()
                    .gap(px(2.))
                    .children(bars),
            )
            .child(
                div()
                    .id("dictation-cancel")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(24.))
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(white(0.1)))
                    .tooltip(tooltip::text("Cancel (Esc)"))
                    .child(icon(Icon::X, 13., theme::faint()))
                    .on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_dictation(cx)))
                    .a11y(
                        Node::new(Role::Button)
                            .name("Cancel dictation")
                            .title("Cancel (Esc)"),
                    ),
            )
            .child({
                let on = started.is_some();
                div()
                    .id("dictation-finish")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(24.))
                    .rounded_full()
                    .bg(if on {
                        theme::accent_strong().into()
                    } else {
                        white(0.1)
                    })
                    .when(on, |d| d.cursor_pointer().hover(|s| s.bg(theme::accent())))
                    .tooltip(tooltip::text(format!(
                        "Finish and transcribe ({})",
                        dictation_keys()
                    )))
                    .child(icon(
                        Icon::Check,
                        13.,
                        if on {
                            gpui::white().into()
                        } else {
                            theme::faint()
                        },
                    ))
                    .on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default())
                    .when(on, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.finish_dictation(cx)))
                    })
                    .a11y(
                        Node::new(Role::Button)
                            .name("Finish dictation")
                            .title(format!("Finish and transcribe ({})", dictation_keys())),
                    )
            });
        return Some(
            pill.a11y(Node::new(Role::Status).name("Recording"))
                .into_any_element(),
        );
    }
    let cannot = super::cannot_record();
    let transcribing = c.phase == Phase::Transcribing;
    let active = !status["active"].is_null();
    let title = if transcribing {
        "Transcribing…".to_string()
    } else if let Some(why) = &cannot {
        why.clone()
    } else if !active {
        "Set up dictation: download a speech model in Settings → Voice input".into()
    } else {
        format!(
            "Dictate ({}, or hold it down while you speak)",
            dictation_keys()
        )
    };
    let disabled = cannot.is_some() || transcribing;
    let button = div()
        .id("dictate")
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(round))
        .rounded(px(6.))
        .when(disabled, |d| d.opacity(0.5))
        .when(!disabled, |d| {
            d.cursor_pointer().hover(|s| s.bg(white(0.05)))
        })
        .tooltip(tooltip::text(title.clone()))
        .child(if transcribing {
            huntaway_widgets::loading::spinner(14., theme::faint())
        } else {
            icon(Icon::Mic, 14., theme::faint()).into_any_element()
        })
        // Keeps the field's selection, where what's heard goes.
        .on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default())
        .when(!disabled, |d| {
            d.on_click(cx.listener(move |this, _, _, cx| {
                if active {
                    this.start_dictation(cx);
                } else {
                    let voice = Route::Settings {
                        tab: Some("voice".into()),
                    };
                    crate::app::page_navigate(&href(&voice), cx);
                }
            }))
        })
        .a11y(
            Node::new(Role::Button)
                .name("Dictate")
                .title(title)
                .disabled(disabled),
        );
    Some(
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .when_some(c.dictation_err.clone(), |d, e| {
                d.child(
                    div()
                        .id("dictation-err")
                        .min_w_0()
                        .truncate()
                        .text_px(11.)
                        .text_color(tw::red_400())
                        .tooltip(tooltip::text(e.clone()))
                        .child(huntaway_a11y::text(e)),
                )
            })
            .child(button)
            .into_any_element(),
    )
}

impl Composer {
    pub(super) fn start_dictation(&mut self, cx: &mut Context<Self>) {
        let ready = self.speech_status().is_some_and(|s| !s["active"].is_null())
            && cannot_record().is_none();
        if !ready || self.phase != Phase::Idle {
            return;
        }
        let Some(start) = RECORDER.with(|r| r.borrow().as_ref().map(|r| r.start.clone())) else {
            return;
        };
        self.dictation_err = None;
        self.phase = Phase::Starting;
        cx.notify();
        let starting = start();
        cx.spawn(async move |this, cx| {
            let r = starting.await;
            let _ = this.update(cx, |c, cx| {
                match r {
                    Err(e) => {
                        c.phase = Phase::Idle;
                        c.dictation_err = Some(e);
                    }
                    // Cancelled while the browser asked for the microphone.
                    Ok(rec) if c.phase != Phase::Starting => rec.cancel(),
                    Ok(rec) => {
                        c.recording = Some(rec);
                        c.started_at = Some(Instant::now());
                        c.phase = Phase::Recording;
                        c.watch_recording(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The level a few times a second, the clock, and the five-minute limit, while it records.
    fn watch_recording(&mut self, cx: &mut Context<Self>) {
        self._tasks.push(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let Ok(go) = this.update(cx, |c, cx| {
                    if c.phase != Phase::Recording {
                        c.level = 0.;
                        return false;
                    }
                    c.level = c.recording.as_ref().map_or(0., |r| r.level());
                    if c.started_at.is_some_and(|s| {
                        s.elapsed() >= Duration::from_secs(model::SPEECH_MAX_SECONDS)
                    }) {
                        c.finish_dictation(cx);
                    }
                    cx.notify();
                    true
                }) else {
                    return;
                };
                if !go {
                    return;
                }
            }
        }));
    }

    pub(super) fn cancel_dictation(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Idle;
        if let Some(r) = self.recording.take() {
            r.cancel();
        }
        cx.notify();
    }

    pub(super) fn finish_dictation(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.recording.take() else {
            return;
        };
        let Some(local) = self.board.borrow().local_host_id.clone() else {
            return;
        };
        self.phase = Phase::Transcribing;
        cx.notify();
        let finished = r.finish();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let r: Result<String, String> = async {
                let pcm = finished.await?;
                // A tap of the button, with nothing said, is nothing to transcribe.
                if (pcm.len() as f64)
                    < model::SPEECH_SAMPLE_RATE as f64 * model::SPEECH_MIN_SECONDS * 2.
                {
                    return Ok(String::new());
                }
                let audio = base64::engine::general_purpose::STANDARD.encode(pcm);
                let v = client
                    .mutate(&local, "speech.transcribe", json!({ "audio": audio }))
                    .await
                    .map_err(|e| error_text(&e).unwrap_or_else(|| "it stopped".into()))?;
                Ok(v["text"].as_str().unwrap_or_default().to_string())
            }
            .await;
            let _ = this.update(cx, |c, cx| {
                c.phase = Phase::Idle;
                match r {
                    Ok(heard) => {
                        c.dictation_err = None;
                        c.input.update(cx, |i, cx| {
                            let text = i.text();
                            let sel = i.selection().range();
                            let (next, caret) =
                                model::insert_dictation(&text, sel.start, sel.end, &heard);
                            if next != text {
                                i.set_text(&next, cx);
                                i.select(Selection::caret(caret), cx);
                            }
                        });
                        if let Some(w) = cx.windows().first().copied() {
                            let input = c.input.clone();
                            let _ = w.update(cx, |_, window, cx| {
                                input.update(cx, |i, cx| i.focus(window, cx))
                            });
                        }
                    }
                    Err(e) => c.dictation_err = Some(format!("Couldn't transcribe it: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ctrl+Shift+D (⌘⇧D) in the field starts and finishes dictation, or held, records until it's let go.
    pub(super) fn on_key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        let shortcut = (if huntaway_widgets::mac() {
            m.platform
        } else {
            m.control
        }) && m.shift
            && !m.alt
            && e.keystroke.key.eq_ignore_ascii_case("d");
        if !shortcut {
            return;
        }
        cx.stop_propagation();
        if e.is_held {
            return;
        }
        match self.phase {
            Phase::Idle => {
                self.pressed_at = Some(Instant::now());
                self.start_dictation(cx);
            }
            Phase::Recording => self.finish_dictation(cx),
            _ => {}
        }
    }

    pub(super) fn on_key_up(&mut self, e: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !e.keystroke.key.eq_ignore_ascii_case("d") {
            return;
        }
        let Some(at) = self.pressed_at.take() else {
            return;
        };
        if at.elapsed() >= Duration::from_millis(300) && self.phase == Phase::Recording {
            self.finish_dictation(cx);
        }
    }
}
