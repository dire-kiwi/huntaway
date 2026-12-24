//! Saying a message instead of typing it (apps/web/src/components/task/Dictation.tsx): a button and Ctrl+Shift+D record,
//! and the board's own host writes down what was said.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use huntaway_client::logic::{base64, speech};
use huntaway_client::{CallError, Pending};
use rune::tok::TextStyle;
use rune::{AudioInputConfig, AudioInputStream, El, Key, KeyEvent, Tx, el, row, task, text};
use serde_json::{Value, json};

use crate::attach::Place;
use crate::state::State;
use crate::theme::{self, type_};
use crate::{icons, ui};

/// A key held longer than this was held to speak: letting go ends it.
const HELD: Duration = Duration::from_millis(300);
/// How often the meter is drawn.
const TICK: Duration = Duration::from_millis(80);
/// How much each bar of the meter moves.
const BARS: [f32; 5] = [0.6, 1.0, 0.8, 1.0, 0.6];

#[derive(Default)]
pub struct Ui {
    now: Phase,
    /// What it is said for.
    place: Option<Place>,
    /// Counts the recordings, so one that opens after it was cancelled is let go.
    turn: u64,
    /// When the shortcut was pressed: it is down since.
    pressed: Option<Instant>,
    error: Option<String>,
}

impl Ui {
    /// What is said now is for `at`.
    pub fn is_for(&self, at: &Place) -> bool {
        self.place.as_ref() == Some(at)
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Starting,
    Recording(Recording),
    Transcribing,
}

struct Recording {
    stream: AudioInputStream,
    heard: Heard,
    since: Instant,
}

type Heard = Arc<Mutex<Vec<f32>>>;

fn start(s: &mut State, at: &Place) {
    if !matches!(s.dictation.now, Phase::Idle) || !matches!(ready(s), Some(true)) {
        return;
    }
    let ui = &mut s.dictation;
    ui.turn += 1;
    (ui.now, ui.place, ui.error) = (Phase::Starting, Some(at.clone()), None);
    let (turn, real) = (ui.turn, s.launched);
    let (tx, pending) = Pending::channel();
    let wake = s.wake();
    // The system may ask whether the app may listen, which takes as long as it takes.
    let started = task::spawn("dictate", move || {
        let heard = Heard::default();
        let into = heard.clone();
        let config = AudioInputConfig::new(speech::RATE, 1).on_samples(move |more| into.lock().unwrap_or_else(PoisonError::into_inner).extend_from_slice(more));
        // A scene or a test listens to nobody.
        let opened = if real { AudioInputStream::open(config) } else { AudioInputStream::open_silent(config) };
        let opened = opened
            .map(|stream| (stream, heard))
            .map_err(|why| CallError { tag: "Unavailable".into(), text: format!("The microphone couldn't be used: {why}") });
        let _taken = tx.send(opened);
        wake();
    });
    if let Err(why) = started {
        return end(s, Some(format!("The microphone couldn't be used: {why}")));
    }
    s.when(pending, move |s, opened, tx| {
        if s.dictation.turn != turn || !matches!(s.dictation.now, Phase::Starting) {
            return;
        }
        match opened {
            Err(why) => end(s, Some(why.text)),
            Ok((stream, heard)) => {
                s.dictation.now = Phase::Recording(Recording { stream, heard, since: Instant::now() });
                tx.wake_after(TICK);
            }
        }
    });
}

fn end(s: &mut State, why: Option<String>) {
    (s.dictation.now, s.dictation.error) = (Phase::Idle, why);
}

/// Stops listening and forgets what was said.
pub fn cancel(s: &mut State) {
    if let Phase::Recording(it) = &s.dictation.now {
        it.stream.stop();
    }
    s.dictation.turn += 1;
    end(s, None);
}

/// Stops listening and has it written down where it was said for.
fn finish(s: &mut State) {
    let Phase::Recording(it) = std::mem::take(&mut s.dictation.now) else { return };
    it.stream.stop();
    let heard = std::mem::take(&mut *it.heard.lock().unwrap_or_else(PoisonError::into_inner));
    let (Some(client), Some(host), Some(place)) = (s.client.clone(), s.board.local_host_id.clone(), s.dictation.place.clone()) else { return };
    if (heard.len() as f32) < speech::RATE as f32 * speech::LEAST {
        return;
    }
    s.dictation.now = Phase::Transcribing;
    let audio = base64::encode(&speech::pcm16(&heard));
    s.when(client.call(&host, "speech.transcribe", json!({ "audio": audio })), move |s, answer, tx| {
        end(s, answer.as_ref().err().map(|why| format!("Couldn't transcribe it: {}", why.text)));
        let said = answer.ok().and_then(|a: Value| a["text"].as_str().map(str::to_owned)).unwrap_or_default();
        let edit = place.edit(s);
        let (from, to) = (edit.anchor.min(edit.focus), edit.anchor.max(edit.focus));
        let (whole, caret) = speech::insert(&edit.text, from, to, &said);
        if whole != edit.text {
            let written = whole.len() + (to - from) - edit.text.len();
            edit.insert(&whole[from..from + written]);
            edit.set_caret(caret);
        }
        tx.focus(place.field(), false);
    });
}

/// Draws the meter while it listens, and ends a recording that is as long as one can be.
pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Phase::Recording(it) = &s.dictation.now else { return false };
    if it.since.elapsed() >= Duration::from_secs(speech::MOST) {
        finish(s);
    } else {
        tx.wake_after(TICK);
    }
    true
}

/// A key pressed in the field of `at`: the shortcut starts or ends a recording, Escape drops it.
pub fn on_key(s: &mut State, at: &Place, k: &KeyEvent) -> bool {
    let here = s.dictation.place.as_ref() == Some(at);
    if k.key == Key::Escape && here && matches!(s.dictation.now, Phase::Starting | Phase::Recording(_)) {
        cancel(s);
        return true;
    }
    if !(k.is_command('d') && k.mods.shift && !k.mods.alt) {
        return false;
    }
    // A key that is held comes again and again.
    if s.dictation.pressed.is_none() {
        s.dictation.pressed = Some(Instant::now());
        match s.dictation.now {
            Phase::Idle => start(s, at),
            Phase::Recording(_) => {
                // The press that ends it isn't one that is held to speak.
                s.dictation.place = Some(at.clone());
                finish(s);
            }
            _ => {}
        }
    }
    true
}

/// The shortcut's key was let go.
pub fn on_key_up(s: &mut State, k: &KeyEvent) -> bool {
    // Without Ctrl, when that was let go first.
    let the_key = match &k.key {
        Key::Command(c) => c.eq_ignore_ascii_case(&'d'),
        Key::Text(c) => c.eq_ignore_ascii_case("d"),
        _ => false,
    };
    if !the_key {
        return false;
    }
    let held = s.dictation.pressed.take().is_some_and(|at| at.elapsed() >= HELD);
    if held && matches!(s.dictation.now, Phase::Recording(_)) {
        finish(s);
    }
    held
}

/// Whether the board's host can write down what is said: nothing when it can't be made to.
fn ready(s: &State) -> Option<bool> {
    let host = s.board.local_host_id.as_deref()?;
    let answer = s.read(host, "speech.status", json!(null), None);
    let status = answer.value()?;
    status["unsupported"].is_null().then(|| !status["active"].is_null())
}

/// The button, or what is being recorded.
pub fn view(s: &State, at: &Place, key: &str) -> Option<El> {
    let ready = ready(s)?;
    let here = s.dictation.place.as_ref() == Some(at);
    if here && matches!(s.dictation.now, Phase::Starting | Phase::Recording(_)) {
        return Some(recording(s));
    }
    let writes = here && matches!(s.dictation.now, Phase::Transcribing);
    let to = at.clone();
    let help = match () {
        () if writes => "Transcribing…",
        () if !ready => "Set up dictation: download a speech model in Settings → Voice input",
        () => "Dictate (Ctrl+Shift+D, or hold it down while you speak)",
    };
    let button = ui::tap(format!("{key}/dictate"), "Dictate").center().size(28.0, 28.0).radius(6.0).hover(theme::hover()).help(help);
    let mark = if writes { ui::spinner(14.0, theme::faint()) } else { ui::icon(&icons::MIC, 14.0, theme::faint()) };
    let button = button.busy(writes).disabled(writes).child(mark).on_press(move |s: &mut State, tx: &mut Tx| {
        if ready {
            start(s, &to);
            tx.focus(to.field(), false);
        } else {
            let _opened = tx.open_url(&format!("{}/settings/voice", s.link.url.trim_end_matches('/')));
        }
    });
    let error = s.dictation.error.as_ref().filter(|_| here);
    let error = error.map(|why| text(why.clone()).key("error").font(type_::FAINT).color(theme::red()).max_w(220.0).truncate().help(why.clone()));
    Some(row().key("dictate").items_center().gap(6.0).children(error).child(button))
}

fn recording(s: &State) -> El {
    let (since, level) = match &s.dictation.now {
        Phase::Recording(it) => (Some(it.since.elapsed().as_secs()), it.stream.rms_level().sqrt() * 1.6),
        _ => (None, 0.0),
    };
    let secs = since.unwrap_or(0);
    let bars = BARS.map(|k| el().w(3.0).h(12.0 * (level.min(1.0) * k * 1.1).clamp(0.15, 1.0)).radius(1.5).fill(theme::accent()));
    let small = |key: &str, label: &str, help: &str| ui::tap(key.to_owned(), label).center().size(24.0, 24.0).radius(12.0).help(help);
    let cancels = small("dictate/cancel", "Cancel dictation", "Cancel (Esc)").hover(theme::hover()).child(ui::icon(&icons::X, 13.0, theme::faint()));
    let ends = small("dictate/finish", "Finish dictation", "Finish and transcribe (Ctrl+Shift+D)")
        .fill(if since.is_some() { theme::accent_strong() } else { theme::hover() })
        .disabled(since.is_none())
        .child(ui::icon(&icons::CHECK, 13.0, if since.is_some() { rune::Color::WHITE } else { theme::faint() }));
    row()
        .key("dictating")
        .role("status")
        .label("Recording")
        .h(28.0)
        .items_center()
        .gap(8.0)
        .pl(10.0)
        .pr(2.0)
        .radius(14.0)
        .fill(theme::raised())
        .border(1.0, theme::line_strong())
        .child(ui::dot(8.0, if since.is_some() { theme::red() } else { theme::faint() }))
        .child(text(format!("{}:{:02}", secs / 60, secs % 60)).font(TextStyle::new(11.0, 400.0)).color(theme::muted()))
        .child(row().h(12.0).items_center().gap(2.0).children(bars))
        .child(row().child(cancels.on_press(cancel)).child(ends.on_press(finish)))
}

#[cfg(test)]
impl Ui {
    /// Has `samples` heard, as a microphone would.
    pub fn hear(&self, samples: &[f32]) {
        if let Phase::Recording(it) = &self.now {
            it.heard.lock().unwrap_or_else(PoisonError::into_inner).extend_from_slice(samples);
        }
    }

    pub fn is_recording(&self) -> bool {
        matches!(self.now, Phase::Recording(_))
    }

    /// As when the shortcut has been down for a tap's time, or for as long as it is held to speak.
    pub fn down_for(&mut self, long: bool) {
        self.pressed = Instant::now().checked_sub(if long { HELD } else { Duration::ZERO });
    }
}
