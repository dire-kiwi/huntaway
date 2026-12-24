//! How an assistant's Google account is connected (apps/web/src/components/task/GoogleCard.tsx): what the host says of
//! it, a test of its sign-in, and what is left to do by hand.

use std::collections::HashMap;

use huntaway_client::model::Request;
use rune::tok::TextStyle;
use rune::{El, Tx, col, row, spacer, text};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::action::{self, Action};
use crate::page::Page;
use crate::reads::Got;
use crate::settings::Tab;
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{cards, icons};

/// Whose account it is, and the request it was opened from.
#[derive(Clone, Debug, PartialEq)]
pub struct Of {
    pub host: String,
    pub profile: String,
    pub asked: Option<(TaskRef, String)>,
}

/// `GoogleStatus` in packages/contracts/src/assistant.ts, as far as it is drawn.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Status {
    connected: bool,
    account: Option<String>,
    problem: Option<String>,
    warnings: Vec<String>,
    server: Option<Server>,
    client_secret: File,
    consent_command: String,
    host: String,
    consent_port: u16,
    verified: Option<bool>,
    verify_error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Server {
    on: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct File {
    path: String,
}

/// What was asked of each account, by its host and profile.
#[derive(Default)]
pub struct Ui {
    all: HashMap<(String, String), One>,
}

#[derive(Default)]
struct One {
    action: Action,
    /// It sets up the server, rather than checking the sign-in.
    sets_up: bool,
    /// What the last action answered.
    answered: Option<Status>,
}

fn act(s: &mut State, of: &Of, sets_up: bool) {
    let whose = (of.host.clone(), of.profile.clone());
    let one = s.google.all.entry(whose.clone()).or_default();
    if one.action.busy() {
        return;
    }
    one.sets_up = sets_up;
    let (method, payload) = if sets_up {
        ("assistant.setupGoogle", json!({ "profile_id": of.profile }))
    } else {
        ("assistant.google", json!({ "profile_id": of.profile, "check": true }))
    };
    let to = whose.clone();
    let then = move |s: &mut State, answer: Option<Value>, _: &mut Tx| {
        if let Some(status) = answer.and_then(|a| serde_json::from_value(a).ok()) {
            s.google.all.entry(to).or_default().answered = Some(status);
        }
    };
    action::run(s, &of.host, method, payload, move |s| &mut s.google.all.entry(whose.clone()).or_default().action, then);
}

/// Opens it for the request of an assistant.
pub fn open(s: &mut State, t: &TaskRef, r: &Request) {
    let Some(task) = s.task(t) else { return };
    let of = Of { host: t.host.clone(), profile: task.profile_id.clone(), asked: Some((t.clone(), r.id.clone())) };
    s.google = Ui::default();
    s.over = Some(Over::Google(of));
}

/// Closes it, and has the request it was opened from look again.
fn close(s: &mut State, tx: &mut Tx) {
    let asked = if let Some(Over::Google(of)) = &s.over { of.asked.clone() } else { None };
    s.close_over(tx);
    let Some((t, id)) = asked else { return };
    let open = s.threads.get(&t).and_then(|v| v.requests.iter().find(|r| r.id == id && r.resolution.is_none()).cloned());
    if let Some(r) = open {
        cards::check_connection(s, &t, &r);
    }
}

fn command(key: &str, said: &str) -> El {
    let copies = said.to_owned();
    let words = text(said.to_owned()).font(TextStyle::new(11.5, 400.0).mono().lh(17.0)).color(theme::fg()).w(0.0).grow(1.0).wrap_anywhere().selectable(true);
    let copy = ui::icon_button(format!("{key}/copy"), "Copy", &icons::COPY, 22.0).on_press(move |_: &mut State, tx: &mut Tx| tx.copy(copies.clone()));
    row().w_full().items_start().gap(6.0).px(8.0).py(4.0).radius(6.0).fill(theme::pre_bg()).border(1.0, theme::line()).child(words).child(copy)
}

fn step(n: usize, parts: Vec<El>) -> El {
    let number = text(format!("{n}.")).font(type_::SMALL).color(theme::faint()).w(16.0);
    row().w_full().items_start().gap(4.0).child(number).child(col().w(0.0).grow(1.0).gap(6.0).children(parts))
}

fn small(said: impl Into<String>, ink: rune::Color) -> El {
    text(said.into()).font(type_::SMALL.lh(18.0)).color(ink).w_full().wrap()
}

fn how(st: &Status, at: &str) -> El {
    let ink = theme::muted();
    let file = &st.client_secret.path;
    let first = format!(
        "In Google Cloud, enable the Gmail, Calendar and Drive APIs and make an OAuth client of type Desktop app. Download its JSON to {file} on {}, readable by you alone:",
        st.host
    );
    let port = st.consent_port;
    col()
        .key("how")
        .w_full()
        .gap(10.0)
        .child(small("How to connect", theme::fg()))
        .child(step(1, vec![small(first, ink), command(&format!("{at}/mode"), &format!("chmod 600 {file}"))]))
        .child(step(
            2,
            vec![
                small("Forward the sign-in's port from this machine:", ink),
                command(&format!("{at}/forward"), &format!("ssh -N -L {port}:127.0.0.1:{port} {}", st.host)),
                small(format!("then sign in on {}, and open the link it prints here:", st.host), ink),
                command(&format!("{at}/consent"), &st.consent_command),
            ],
        ))
        .child(step(
            3,
            vec![
                small("Check again. The guide has the details:", ink),
                crate::guide::link(&format!("{at}/guide"), "An assistant host", "assistant", "an-assistant-host"),
            ],
        ))
}

/// What the host says of the account, and what can be done about it.
pub fn card(s: &State, of: &Of) -> El {
    let whose = (of.host.clone(), of.profile.clone());
    let read = s.read_as::<Status>(&of.host, "assistant.google", json!({ "profile_id": of.profile }), None);
    let none = One::default();
    let ui = s.google.all.get(&whose).unwrap_or(&none);
    let acted = ui.answered.as_ref();
    // Settings show those of all profiles beside each other.
    let at = if of.asked.is_some() { "google".to_owned() } else { format!("google/{}/{}", of.host, of.profile) };
    let refused = if let (Got::Refused(why), None) = (&read, acted) { Some(why.to_string()) } else { None };
    let why = ui.action.error.clone().or(refused);
    let error = why.map(|why| ui::error_text(&why).key("error"));
    let Some(st) = acted.or_else(|| read.is().map(|st| &**st)) else {
        return col().w_full().child(error.unwrap_or_else(|| ui::spinner(14.0, theme::faint()).key("reading")));
    };
    let press = |key: &str, title: &str, kind, sets_up: bool, help: &str| {
        let of = of.clone();
        let look = Look { icon: None, busy: ui.action.busy() && ui.sets_up == sets_up, disabled: ui.action.busy() };
        ui::button(format!("{at}/{key}"), title, kind, look).help(help.to_owned()).on_press(move |s: &mut State| act(s, &of, sets_up))
    };
    let light = match () {
        () if !st.connected => theme::faint(),
        () if st.verified == Some(false) => theme::amber(),
        () => theme::green(),
    };
    let stands = if st.connected { format!("Connected as {}", st.account.as_deref().unwrap_or("?")) } else { "Not connected".into() };
    let (check, help) = if st.connected { ("Test", "Check with Google that its sign-in still works") } else { ("Check again", "Look again") };
    let head = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(ui::dot(8.0, light))
        .child(text(stands).font(type_::NAV).color(theme::fg()).shrink().truncate())
        .child(spacer())
        .child(press("check", check, Kind::Ghost, false, help));
    let about = format!(
        "Gmail, Calendar and Drive for the assistant and its routines, through a Google Workspace MCP server on {}. Project tasks don't get it.",
        st.host
    );
    let on = st.server.as_ref().is_some_and(|s| s.on);
    let server = (!on).then(|| {
        let title = if st.server.is_some() { "Switch the Google server on" } else { "Add the Google server" };
        row().key("server").child(press("setup", title, Kind::Secondary, true, "The assistant's agents then have its tools"))
    });
    let amber = |(i, why): (usize, &String)| small(why.clone(), theme::amber_ink()).key(format!("warning/{i}"));
    let wrong = st.verify_error.iter().chain(&st.problem).chain(&st.warnings).enumerate().map(amber);
    col()
        .w_full()
        .gap(10.0)
        .child(head.key("head"))
        .child(small(about, theme::muted()).key("about"))
        .children((st.verified == Some(true)).then(|| small("Google took its sign-in just now.", theme::green()).key("verified")))
        .children(wrong)
        .children(server)
        .children((!st.connected).then(|| how(st, &at)))
        .children(error)
}

pub fn dialog(s: &State, of: &Of) -> El {
    let done = ui::button("google/done", "Done", Kind::Primary, Look::default()).on_press(close);
    let settings = ui::button("google/settings", "Open Settings → Assistant", Kind::Ghost, Look::default()).on_press(|s: &mut State, tx: &mut Tx| {
        close(s, tx);
        s.visit(Page::Settings(Tab::Assistant));
    });
    let foot = row().w_full().child(settings).child(spacer()).child(done);
    ui::dialog("google", "Google for the assistant", 560.0, vec![card(s, of).key("card")], foot, close)
}
