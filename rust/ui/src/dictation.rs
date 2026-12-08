//! Dictation (task/Dictation.tsx, HE-89): the microphone button beside a field, and while it records, a pill with the
//! time, the level, cancel and finish. Ctrl+Shift+D (⌘⇧D) in the field starts and finishes it, or held down, records
//! until it is let go; Escape cancels. What was said is transcribed by the page's own host (`speech.*`) and put in at the
//! field's caret. The microphone is the platform's ([`set_recorder`]).
//!
//! The field's view draws the [`Dictation`] where the button goes and wraps the field with [`keys`].

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use base64::Engine as _;
use futures::future::LocalBoxFuture;
use gpui::{
    AnyElement, App, Context, Entity, IntoElement, KeyDownEvent, KeyUpEvent, ParentElement, Render,
    Stateful, Styled, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::query::{Query, QueryOptions, QueryState};
use huntaway_editor::{Selection, TextInput};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw, white};
use huntaway_widgets::{Icon, icon, tooltip};
use serde_json::{Value, json};
use web_time::Instant;

use crate::composer::model;
use crate::settings::voice::dictation_keys;
use crate::task::model::error_text;

/// A recording going (speech/recorder.ts's `Recording`).
pub trait Recording {
    /// How loud it is now, from 0 to 1.
    fn level(&self) -> f32;
    /// Stops, and gives what was recorded as 16 kHz mono 16-bit little-endian PCM.
    fn finish(self: Box<Self>) -> LocalBoxFuture<'static, Result<Vec<u8>, String>>;
    /// Stops and keeps nothing.
    fn cancel(self: Box<Self>);
}

type StartRecording = Rc<dyn Fn() -> LocalBoxFuture<'static, Result<Box<dyn Recording>, String>>>;

/// The platform's microphone: why it can't record (None when it can), and how to start.
struct Recorder {
    cannot: Option<String>,
    start: StartRecording,
}

thread_local! {
    static RECORDER: RefCell<Option<Recorder>> = const { RefCell::new(None) };
}

/// The platform's microphone: `cannot` says why it can't record (no microphone API outside a secure context), else
/// `start` asks for it and starts recording.
pub fn set_recorder(
    cannot: Option<String>,
    start: impl Fn() -> LocalBoxFuture<'static, Result<Box<dyn Recording>, String>> + 'static,
) {
    RECORDER.with(|r| {
        *r.borrow_mut() = Some(Recorder {
            cannot,
            start: Rc::new(start),
        })
    });
}

/// How to start recording, or why this page can't.
fn recorder() -> Result<StartRecording, String> {
    RECORDER.with(|r| match &*r.borrow() {
        Some(Recorder {
            cannot: Some(why), ..
        }) => Err(why.clone()),
        Some(r) => Ok(r.start.clone()),
        None => Err("Dictation isn't in this app yet".into()),
    })
}

/// A press of the shortcut held longer than this records until it is let go.
const HOLD: Duration = Duration::from_millis(300);
/// Where the speech models are downloaded (Settings → Voice input).
const SETTINGS: &str = "/settings/voice";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Idle,
    Starting,
    Recording,
    Transcribing,
}

pub struct Dictation {
    client: Client,
    input: Entity<TextInput>,
    /// `speech.status` of the page's own host, once that's known.
    status: Option<(String, Query)>,
    phase: Phase,
    recording: Option<Box<dyn Recording>>,
    started_at: Option<Instant>,
    level: f32,
    /// When the shortcut that started a recording went down, while it is held.
    pressed_at: Option<Instant>,
    err: Option<String>,
    _watch: Option<gpui::Task<()>>,
    _follow: gpui::Task<()>,
}

impl Dictation {
    pub fn new(client: Client, input: Entity<TextInput>, cx: &mut Context<Self>) -> Self {
        // The status is asked for once the board says which host is the page's own.
        let board = client.board().clone();
        let follow = cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = board.changes();
            let host = loop {
                if let Some(h) = board.get().local_host_id.clone() {
                    break h;
                }
                if changes.next().await.is_none() {
                    return;
                }
            };
            let Ok(state) = this.update(cx, |d, cx| {
                let options = QueryOptions::default();
                let q = d.client.query(&host, "speech.status", Value::Null, options);
                let state = q.state.clone();
                d.status = Some((host, q));
                cx.notify();
                state
            }) else {
                return;
            };
            let mut changes = state.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Self {
            client,
            input,
            status: None,
            phase: Phase::Idle,
            recording: None,
            started_at: None,
            level: 0.,
            pressed_at: None,
            err: None,
            _watch: None,
            _follow: follow,
        }
    }

    fn status(&self) -> Option<Value> {
        match self.status.as_ref().map(|(_, q)| q.state.get()) {
            Some(QueryState {
                value: Some(Ok(v)), ..
            }) => Some(v),
            _ => None,
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let active = self.status().is_some_and(|s| !s["active"].is_null());
        if !active || self.phase != Phase::Idle {
            return;
        }
        let Ok(start) = recorder() else { return };
        self.err = None;
        self.phase = Phase::Starting;
        cx.notify();
        let starting = start();
        cx.spawn(async move |this, cx| {
            let (mut recording, err) = match starting.await {
                Ok(r) => (Some(r), None),
                Err(e) => (None, Some(e)),
            };
            let _ = this.update(cx, |d, cx| {
                // Not if it was cancelled while the browser asked for the microphone.
                if d.phase != Phase::Starting {
                    return;
                }
                d.err = err;
                d.phase = Phase::Idle;
                if let Some(r) = recording.take() {
                    d.recording = Some(r);
                    d.started_at = Some(Instant::now());
                    d.phase = Phase::Recording;
                    d.watch(cx);
                }
                cx.notify();
            });
            // Nothing took it: cancelled, or its field was closed meanwhile.
            if let Some(r) = recording {
                r.cancel();
            }
        })
        .detach();
    }

    /// The level a few times a second, the clock, and the five-minute limit, while it records.
    fn watch(&mut self, cx: &mut Context<Self>) {
        self._watch = Some(cx.spawn(async move |this, cx| {
            let mut on = true;
            while on {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let Ok(still) = this.update(cx, |d, cx| {
                    if d.phase != Phase::Recording {
                        d.level = 0.;
                        return false;
                    }
                    d.level = d.recording.as_ref().map_or(0., |r| r.level());
                    let limit = Duration::from_secs(model::SPEECH_MAX_SECONDS);
                    if d.started_at.is_some_and(|s| s.elapsed() >= limit) {
                        d.finish(cx);
                    }
                    cx.notify();
                    true
                }) else {
                    return;
                };
                on = still;
            }
        }));
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Idle;
        if let Some(r) = self.recording.take() {
            r.cancel();
        }
        cx.notify();
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        let (Some(r), Some(host)) = (
            self.recording.take(),
            self.status.as_ref().map(|s| s.0.clone()),
        ) else {
            return;
        };
        self.phase = Phase::Transcribing;
        cx.notify();
        let finished = r.finish();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let heard: Result<String, String> = async {
                let pcm = finished.await?;
                // A tap of the button, with nothing said, is nothing to transcribe.
                let shortest = model::SPEECH_SAMPLE_RATE as f64 * model::SPEECH_MIN_SECONDS * 2.;
                if (pcm.len() as f64) < shortest {
                    return Ok(String::new());
                }
                let audio = base64::engine::general_purpose::STANDARD.encode(pcm);
                let v = client
                    .mutate(&host, "speech.transcribe", json!({ "audio": audio }))
                    .await
                    .map_err(|e| error_text(&e).unwrap_or_else(|| "it stopped".into()))?;
                Ok(v["text"].as_str().unwrap_or_default().to_string())
            }
            .await;
            let _ = this.update(cx, |d, cx| {
                d.phase = Phase::Idle;
                d.err = None;
                match heard {
                    Ok(heard) => d.put_in(&heard, cx),
                    Err(e) => d.err = Some(format!("Couldn't transcribe it: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts what was heard in at the field's selection, which has the keyboard again.
    fn put_in(&mut self, heard: &str, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| {
            let text = i.text();
            let sel = i.selection().range();
            let (next, caret) = model::insert_dictation(&text, sel.start, sel.end, heard);
            if next != text {
                i.set_text(&next, cx);
                i.select(Selection::caret(caret), cx);
            }
        });
        let input = self.input.clone();
        if let Some(w) = cx.windows().first().copied() {
            let _ = w.update(cx, |_, window, cx| {
                input.update(cx, |i, cx| i.focus(window, cx))
            });
        }
    }

    /// Escape cancels a recording: whether there was one.
    pub fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        let on = matches!(self.phase, Phase::Recording | Phase::Starting);
        if on {
            self.cancel(cx);
        }
        on
    }

    fn key_down(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        let held = if huntaway_widgets::mac() {
            m.platform
        } else {
            m.control
        };
        if !(held && m.shift && !m.alt && e.keystroke.key.eq_ignore_ascii_case("d")) {
            return;
        }
        cx.stop_propagation();
        if e.is_held {
            return;
        }
        match self.phase {
            Phase::Idle => {
                self.pressed_at = Some(Instant::now());
                self.start(cx);
            }
            Phase::Recording => self.finish(cx),
            _ => {}
        }
    }

    fn key_up(&mut self, e: &KeyUpEvent, cx: &mut Context<Self>) {
        if !e.keystroke.key.eq_ignore_ascii_case("d") {
            return;
        }
        if let Some(at) = self.pressed_at.take()
            && at.elapsed() >= HOLD
            && self.phase == Phase::Recording
        {
            self.finish(cx);
        }
    }

    /// While it records (`RecordingPill`): the time, how loud it is, and cancel and finish. Before the microphone is
    /// given, the time waits.
    fn pill(&self, size: f32, cx: &mut Context<Self>) -> AnyElement {
        let started = self.started_at.filter(|_| self.phase == Phase::Recording);
        let ms = started.map_or(0, |s| s.elapsed().as_millis() as i64);
        let on = started.is_some();
        let bars = [0.6f32, 1., 0.8, 1., 0.6].map(|k| {
            let h = (self.level * k * 110.).clamp(15., 100.) / 100. * 12.;
            div().w(px(3.)).h(px(h)).rounded_full().bg(theme::accent())
        });
        let round = |id: &'static str, title: String, name: &'static str, enabled: bool| {
            let node = Node::new(Role::Button).name(name).title(title.clone());
            let button = div()
                .id(id)
                .child(huntaway_a11y::open(node.disabled(!enabled)))
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded_full()
                .tooltip(tooltip::text(title));
            // Keeps the field's selection, where what is heard goes.
            button.on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default())
        };
        let dot = if on { tw::red_500().into() } else { white(0.3) };
        let cancel = round(
            "dictation-cancel",
            "Cancel (Esc)".into(),
            "Cancel dictation",
            true,
        )
        .cursor_pointer()
        .hover(|s| s.bg(white(0.1)))
        .child(icon(Icon::X, 13., theme::faint()))
        .on_click(cx.listener(|d, _, _, cx| d.cancel(cx)));
        let finish = round(
            "dictation-finish",
            format!("Finish and transcribe ({})", dictation_keys()),
            "Finish dictation",
            on,
        )
        .bg(if on {
            theme::accent_strong().into()
        } else {
            white(0.1)
        })
        .child(icon(
            Icon::Check,
            13.,
            if on {
                gpui::white().into()
            } else {
                theme::faint()
            },
        ))
        .when(on, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(theme::accent()))
                .on_click(cx.listener(|d, _, _, cx| d.finish(cx)))
        });
        div()
            .flex()
            .flex_none()
            .h(px(size))
            .items_center()
            .gap(px(8.))
            .rounded_full()
            .border_1()
            .border_color(theme::line_strong())
            .bg(theme::raised())
            .pr(px(2.))
            .pl(px(10.))
            .child(div().size(px(8.)).flex_none().rounded_full().bg(dot))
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
            .child(cancel)
            .child(finish)
            .a11y(Node::new(Role::Status).name("Recording"))
            .into_any_element()
    }
}

/// A recording doesn't outlive its field's view.
impl Drop for Dictation {
    fn drop(&mut self) {
        if let Some(r) = self.recording.take() {
            r.cancel();
        }
    }
}

/// `field`'s element with dictation's shortcut.
pub fn shortcut(field: Stateful<gpui::Div>, dictation: &Entity<Dictation>) -> Stateful<gpui::Div> {
    let (down, up) = (dictation.clone(), dictation.clone());
    field
        .on_key_down(move |e, _, cx| down.update(cx, |d, cx| d.key_down(e, cx)))
        .on_key_up(move |e, _, cx| up.update(cx, |d, cx| d.key_up(e, cx)))
}

/// `field`'s element with dictation's keys: the shortcut, and Escape while it records, before the field (or the dialog
/// it's in) takes it.
pub fn keys(field: Stateful<gpui::Div>, dictation: &Entity<Dictation>) -> Stateful<gpui::Div> {
    let escape = dictation.clone();
    shortcut(field, dictation).capture_action(
        move |_: &huntaway_editor::Escape, _: &mut Window, cx: &mut App| {
            if escape.update(cx, |d, cx| d.escape(cx)) {
                cx.stop_propagation();
            }
        },
    )
}

impl Render for Dictation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Nothing where the host can't transcribe, or before it has said whether it can.
        let Some(status) = self.status().filter(|s| s["unsupported"].is_null()) else {
            return div().into_any_element();
        };
        let size = if huntaway_widgets::narrow(window) {
            36.
        } else {
            28.
        };
        if matches!(self.phase, Phase::Recording | Phase::Starting) {
            return self.pill(size, cx);
        }
        let cannot = recorder().err();
        let transcribing = self.phase == Phase::Transcribing;
        let active = !status["active"].is_null();
        let disabled = cannot.is_some() || transcribing;
        let title = if transcribing {
            "Transcribing…".to_string()
        } else if let Some(why) = cannot {
            why
        } else if !active {
            "Set up dictation: download a speech model in Settings → Voice input".into()
        } else {
            format!(
                "Dictate ({}, or hold it down while you speak)",
                dictation_keys()
            )
        };
        let node = Node::new(Role::Button)
            .name("Dictate")
            .title(title.clone())
            .disabled(disabled);
        let button = div()
            .id("dictate")
            .child(huntaway_a11y::open(node))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded(px(6.))
            .tooltip(tooltip::text(title))
            .when(disabled, |d| d.opacity(0.5))
            .child(if transcribing {
                huntaway_widgets::loading::spinner(14., theme::faint())
            } else {
                icon(Icon::Mic, 14., theme::faint()).into_any_element()
            })
            .when(!disabled, |d| {
                huntaway_widgets::focus::button(d)
                    .cursor_pointer()
                    .hover(|s| s.bg(white(0.05)))
                    .on_click(cx.listener(move |d, _, _, cx| {
                        if active {
                            d.start(cx)
                        } else {
                            crate::app::page_navigate(SETTINGS, cx)
                        }
                    }))
            })
            // Keeps the field's selection, where what is heard goes.
            .on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default());
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .when_some(self.err.clone(), |d, e| {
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
            .into_any_element()
    }
}
