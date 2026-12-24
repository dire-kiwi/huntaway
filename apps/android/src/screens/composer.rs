//! Where a message to an agent is written (apps/mobile/src/components/composer.tsx). A draft is its task's, kept while
//! other screens are open.

use std::collections::HashMap;
use std::time::Duration;

use huntaway_client::logic::thread::after_send;
use huntaway_platform::dictation::Phase;
use rune::{Color, El, ScrollSpec, TextEdit, Tx, col, edit_access, row, text};
use serde_json::json;

use crate::screens::action::{self, Action};
use crate::screens::task;
use crate::state::{State, TaskRef};
use crate::theme::{self, radius, space, type_};
use crate::{icons, ui};

#[derive(Default)]
pub struct Ui {
    drafts: HashMap<TaskRef, Draft>,
}

#[derive(Default)]
struct Draft {
    edit: TextEdit,
    sending: Action,
    stopping: Action,
    /// The number of the last send while it holds back Stop: until a second after it ended, so that a second tap on Send
    /// doesn't stop the agent it just told something.
    sent: Option<u64>,
    sends: u64,
}

impl Ui {
    fn draft(&mut self, t: &TaskRef) -> &mut Draft {
        self.drafts.entry(t.clone()).or_default()
    }

    pub fn text(&self, t: &TaskRef) -> &str {
        self.drafts.get(t).map_or("", |d| &d.edit.text)
    }
}

/// What the round button does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Does {
    Send,
    Stop,
    Nothing,
}

fn does(d: &Draft, running: bool) -> Does {
    match () {
        () if d.sending.busy() => Does::Nothing,
        () if !d.edit.text.trim().is_empty() => Does::Send,
        () if running && d.sent.is_none() => Does::Stop,
        () => Does::Nothing,
    }
}

fn owner(t: &TaskRef) -> String {
    format!("composer/{}/{}", t.host, t.id)
}

fn go(s: &mut State, t: &TaskRef, queue: bool) {
    let running = task::of(s, t).is_some_and(|task| task.running);
    let at = t.clone();
    match does(s.composer.draft(t), running) {
        Does::Nothing => {}
        Does::Stop => {
            if !s.composer.draft(t).stopping.busy() {
                action::run(s, &t.host, "tasks.stop", json!({ "id": t.id }), move |s| &mut s.composer.draft(&at).stopping, |_, _, _| {});
            }
        }
        Does::Send => send(s, t, queue),
    }
}

fn send(s: &mut State, t: &TaskRef, queue: bool) {
    if s.client.is_none() {
        return;
    }
    s.dictation.cancel(&owner(t));
    let draft = s.composer.draft(t);
    draft.sends += 1;
    let nth = draft.sends;
    draft.sent = Some(nth);
    let sent = draft.edit.text.clone();
    let mut payload = json!({ "id": t.id, "text": sent.trim() });
    if queue {
        payload["queue"] = true.into();
    }
    let (at, to) = (t.clone(), t.clone());
    let done = move |s: &mut State, ok: bool, tx: &mut Tx| {
        let draft = s.composer.draft(&to);
        if ok {
            let left = after_send(&draft.edit.text, &sent).to_owned();
            if left != draft.edit.text {
                draft.edit.replace_text(left);
            }
        }
        s.after(tx, Duration::from_secs(1), move |s, _| {
            let draft = s.composer.draft(&to);
            draft.sent = draft.sent.filter(|n| *n != nth);
        });
    };
    action::run(s, &t.host, "tasks.send", payload, move |s| &mut s.composer.draft(&at).sending, done);
}

/// A field of several lines that grows with what is written up to `tall`, then scrolls.
pub(super) fn growing(field: El, round: f32, tall: f32) -> El {
    let clear = Color::TRANSPARENT;
    let bare = field.return_inserts_newline(true).fill(clear).border(0.0, clear).focus_border(clear);
    col()
        .max_h(tall)
        .radius(round)
        .fill(theme::panel2())
        .border(1.0, theme::line())
        .focus_visible_within_ring(1.0, -1.0, theme::accent())
        .child(col().key("scroll").w_full().shrink().min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(bare))
}

fn round(key: String, label: &str, off: bool) -> El {
    let shape = ui::tap(key, label).center().size(44.0, 44.0).radius(radius::PILL).fill(theme::raised()).border(1.0, theme::line_strong());
    if off { shape.disabled(true).opacity(0.45) } else { shape }
}

/// The microphone of the field `owner`, on a phone that can hear.
pub(super) fn mic(s: &State, owner: &str, text: &str, write: impl Fn(&mut State, &str) + Clone + 'static) -> Option<El> {
    if !s.dictation.available() {
        return None;
    }
    let phase = s.dictation.phase(owner);
    let on = phase.is_some();
    let busy = matches!(phase, Some(Phase::Starting | Phase::Stopping));
    let color = if on { theme::red() } else { theme::muted() };
    let mark = if busy { ui::spinner(18.0, color) } else { ui::icon(if on { icons::MIC } else { icons::MIC_OUTLINE }, 20.0, color) };
    let shape = round(format!("{owner}/mic"), if on { "Stop dictating" } else { "Dictate" }, false);
    let shape = if on { shape.fill(color.alpha(0.16)).border(1.0, color.alpha(0.7)) } else { shape };
    let (owner, text) = (owner.to_owned(), text.to_owned());
    let press = move |s: &mut State| s.dictation.toggle(&owner, &text, write.clone());
    Some(shape.a11y_selected(on).busy(busy).child(mark).on_press(press))
}

/// What the composer says and offers.
pub struct Bar<'a> {
    pub running: bool,
    pub queued: Option<&'a str>,
    /// The agent takes messages in its turn, so there is a choice to have this one wait for the next.
    pub queueable: bool,
    pub placeholder: &'a str,
}

pub fn view(s: &State, t: &TaskRef, bar: &Bar<'_>) -> El {
    let fresh = Draft::default();
    let draft = s.composer.drafts.get(t).unwrap_or(&fresh);
    let me = owner(t);
    let does = does(draft, bar.running);
    let typed = !draft.edit.text.trim().is_empty();
    let errors = [draft.sending.error.as_deref(), draft.stopping.error.as_deref(), s.dictation.error(&me)];
    let queued = bar.queued.filter(|q| !q.is_empty()).map(|q| {
        row()
            .key("queued")
            .w_full()
            .items_center()
            .gap(space::SM)
            .child(ui::icon(icons::TIME_OUTLINE, 14.0, theme::faint()))
            .child(text(format!("Queued: {}", q.lines().next().unwrap_or(q))).font(type_::FAINT).color(theme::faint()).grow(1.0).truncate())
    });
    let hint = match s.dictation.phase(&me) {
        Some(Phase::Listening) => "Listening…",
        _ if bar.running => "Steer the agent",
        _ => bar.placeholder,
    };
    let (at, edited) = (t.clone(), t.clone());
    let field = ui::input(me.clone(), bar.placeholder, hint, &draft.edit)
        .min_h(44.0)
        .px(space::LG)
        .py(11.0)
        .on_edit(edit_access(move |s: &mut State| &mut s.composer.draft(&at).edit))
        .on_input_change(move |s: &mut State, _: &mut Tx| {
            let text = s.composer.text(&edited).to_owned();
            s.dictation.edited(&owner(&edited), &text);
        });
    let field = growing(field, 22.0, 140.0).key("field").grow(1.0).shrink();
    let later = (bar.queueable && typed).then(|| {
        let t = t.clone();
        round(format!("{me}/queue"), "Queue for when the agent finishes its turn", does != Does::Send)
            .child(ui::icon(icons::TIME_OUTLINE, 20.0, theme::fg()))
            .on_press(move |s: &mut State| go(s, &t, true))
    });
    let busy = draft.sending.busy() || draft.stopping.busy();
    let stop = does == Does::Stop;
    let mark = match () {
        () if busy => ui::spinner(18.0, theme::fg()),
        () if stop => ui::icon(icons::STOP, 18.0, theme::red()),
        () => ui::icon(icons::ARROW_UP, 22.0, theme::fg()),
    };
    let main = round(format!("{me}/send"), if stop { "Stop the agent" } else { "Send" }, does == Does::Nothing || draft.stopping.busy());
    let main = if stop { main } else { main.fill(theme::accent_strong()).border(0.0, theme::accent_strong()) };
    let (to, dictated) = (t.clone(), t.clone());
    let main = main.busy(busy).child(mark).on_press(move |s: &mut State| go(s, &to, false));
    let mic = mic(s, &me, &draft.edit.text, move |s, said| s.composer.draft(&dictated).edit.replace_text(said));
    col()
        .key("composer")
        .w_full()
        .px(space::MD)
        .py(space::SM)
        .gap(6.0)
        .fill(theme::panel())
        .children(queued)
        .children(errors.into_iter().flatten().map(ui::error_text))
        .child(row().key("bar").w_full().items_end().gap(space::SM).child(field).children(mic).children(later).child(main))
}
