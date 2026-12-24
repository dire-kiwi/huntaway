//! The models that write down what is said (`VoicePanel` of apps/web/src/components/settings/panels.tsx).

use std::time::Duration;

use rune::tok::TextStyle;
use rune::{El, col, row, text};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Heading, bar, boxed, faint, panel as page};
use crate::action::{self, Action};
use crate::confirm::{self, Confirm};
use crate::icons;
use crate::reads::Got;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Model {
    id: String,
    name: String,
    description: String,
    size: u64,
    languages: Vec<String>,
    recommended: bool,
    installed: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Download {
    model: String,
    /// `downloading` or `verifying`.
    phase: String,
    received: u64,
    total: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Failed {
    model: String,
    reason: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Status {
    unsupported: Option<String>,
    models: Vec<Model>,
    active: Option<String>,
    downloading: Option<Download>,
    failed: Option<Failed>,
}

#[derive(Default)]
pub struct Ui {
    action: Action,
    /// The call that was made last, and the model it is of.
    doing: (&'static str, String),
}

fn size(n: u64) -> String {
    if n >= 1_000_000_000 { format!("{:.1} GB", n as f64 / 1e9) } else { format!("{} MB", (n as f64 / 1e6).round()) }
}

fn languages(m: &Model) -> String {
    match m.languages.as_slice() {
        [one] if one == "en" => "English".into(),
        many if many.len() > 4 => format!("{} languages", many.len()),
        few => few.join(", "),
    }
}

fn act(s: &mut State, method: &'static str, model: &str) {
    let Some(host) = s.board.local_host_id.clone().filter(|_| !s.settings.voice.action.busy()) else { return };
    s.settings.voice.doing = (method, model.to_owned());
    let payload = if method == "speech.cancel" { Value::Null } else { json!({ "model": model }) };
    action::run(s, &host, method, payload, |s| &mut s.settings.voice.action, |s, _, _| s.reread(&["speech.status"]));
}

fn remove(s: &mut State, m: &Model) {
    let Some(host) = s.board.local_host_id.clone() else { return };
    let asked = Confirm {
        title: "Remove the model".into(),
        body: format!("Delete {} ({}) from this server? You can download it again.", m.name, size(m.size)),
        does: "Remove",
        host,
        method: "speech.remove",
        payload: json!({ "model": m.id }),
        then: Box::new(|s, _| s.reread(&["speech.status"])),
    };
    confirm::ask(s, asked);
}

fn line(s: &State, st: &Status, m: &Model) -> El {
    let ui = &s.settings.voice;
    let active = st.active.as_ref() == Some(&m.id);
    let mine = st.downloading.as_ref().filter(|d| d.model == m.id);
    let busy = ui.action.busy();
    let press = |method: &'static str, title: &str, kind, off: bool| {
        let id = m.id.clone();
        let look = Look { busy: busy && ui.doing == (method, m.id.clone()), disabled: busy || off, icon: None };
        ui::button(format!("{method}/{}", m.id), title, kind, look).on_press(move |s: &mut State| act(s, method, &id))
    };
    let right = if mine.is_some() {
        vec![press("speech.cancel", "Cancel", Kind::Ghost, false)]
    } else if m.installed {
        let it = m.clone();
        let look = Look { disabled: busy, ..Look::default() };
        let gone = ui::button(format!("speech.remove/{}", m.id), "Remove", Kind::Ghost, look).on_press(move |s: &mut State| remove(s, &it));
        (!active).then(|| press("speech.select", "Use", Kind::Secondary, false)).into_iter().chain([gone]).collect()
    } else {
        vec![press("speech.download", "Download", Kind::Secondary, st.downloading.is_some())]
    };
    let name = row()
        .items_center()
        .gap(8.0)
        .child(text(m.name.clone()).font(TextStyle::new(13.0, 500.0)).color(theme::fg()))
        .children(m.recommended.then(|| ui::tag("Recommended", theme::accent(), theme::accent().alpha(0.15)).key("recommended")))
        .children(active.then(|| {
            let said = text("In use").font(type_::FAINT).color(theme::green());
            row().key("active").items_center().gap(4.0).child(ui::icon(&icons::CHECK, 12.0, theme::green())).child(said)
        }));
    let going = mine.map(|d| {
        let said =
            if d.phase == "downloading" { format!("Downloading… {} of {}", size(d.received), size(d.total)) } else { "Checking the download…".into() };
        let says = row().items_center().gap(6.0).child(ui::spinner(12.0, theme::faint())).child(faint(said).w(0.0).grow(1.0));
        col().key("going").w_full().gap(6.0).pt(4.0).child(says.w_full()).child(bar(d.received as f32 / d.total.max(1) as f32))
    });
    let words = col().w(0.0).grow(1.0).gap(2.0).child(name).child(faint(format!("{} · {} · {}", m.description, languages(m), size(m.size)))).children(going);
    row().key(m.id.clone()).w_full().items_center().gap(10.0).px(16.0).py(12.0).child(words).children(right)
}

pub fn panel(s: &State) -> El {
    let host = s.board.local_host_id.clone().unwrap_or_default();
    let renews = matches!(s.read(&host, "speech.status", Value::Null, None).value(), Some(v) if !v["downloading"].is_null());
    let read = s.read_as::<Status>(&host, "speech.status", Value::Null, renews.then_some(Duration::from_secs(1)));
    let red = |key: &str, why: String| ui::error_text(&why).key(key.to_owned());
    let mut body = Vec::new();
    body.extend(s.settings.voice.action.error.clone().map(|why| red("refused", why)));
    match read {
        Got::Asking => body.push(ui::spinner(14.0, theme::faint())),
        Got::Refused(why) => body.push(red("read", why)),
        Got::Is(st) => {
            body.extend(st.unsupported.as_ref().map(|why| red("unsupported", format!("This server can't transcribe: {why}."))));
            body.extend(st.failed.as_ref().map(|f| {
                let name = st.models.iter().find(|m| m.id == f.model).map_or(&f.model, |m| &m.name);
                red("failed", format!("Downloading {name} failed: {}", f.reason))
            }));
            body.push(boxed("models", st.models.iter().map(|m| line(s, &st, m)).collect()));
        }
    }
    let chord = if cfg!(target_os = "macos") { "⌘⇧D" } else { "Ctrl+Shift+D" };
    let heading = Heading {
        title: "Voice input",
        about: format!(
            "Dictate into a message with the microphone beside it, or {chord} in the field. It's transcribed on this server, with a model it downloads."
        ),
        help: Some(
            "Press the keys once to start and again to finish, or hold them down while you speak; Esc cancels. A recording can be up to five minutes.\nNothing you say leaves this server: the models come from Hugging Face, and once one is downloaded, dictation works offline. The model is loaded the first time you dictate, and let go after ten minutes without.",
        ),
        ..Heading::default()
    };
    page(heading, body)
}
