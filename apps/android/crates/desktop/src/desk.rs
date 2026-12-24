//! What a task's agent sees on its host's desktop, and what it did there (apps/web/src/components/task/Desktop.tsx).

use std::time::Duration;

use huntaway_client::logic::base64;
use huntaway_client::logic::board::ago;
use huntaway_client::{Pending, model};
use rune::tok::TextStyle;
use rune::{Color, El, col, el, row, text};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::film::Film;
use crate::icons;
use crate::state::{State, TaskRef};
use crate::task::Aside;
use crate::theme::{self, type_};
use crate::ui;

/// How often it is looked at while it shows in a window that is looked at.
const LOOKS: i64 = 700;

#[derive(Default)]
pub struct Ui {
    task: Option<TaskRef>,
    film: Film,
    seen: Option<Seen>,
    /// Why there is no newer picture.
    reason: Option<String>,
    asked: Option<Pending<Value>>,
    ask_at: i64,
}

/// `DesktopFrame`, but for its picture.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Seen {
    pid: Option<i64>,
    window_id: Option<i64>,
    hash: Option<String>,
}

/// `DesktopOp`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Op {
    id: String,
    summary: String,
    status: String,
    result: Option<String>,
    created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Did {
    ops: Vec<Op>,
}

/// Whether agents of the task's host may use its desktop.
fn is_there(s: &State, task: &model::Task) -> bool {
    let answer = s.read(&task.host_id, "desktop.status", Value::Null, None);
    answer.value().is_some_and(|st| st["enabled"] == true && !st["installed"].is_null())
}

fn toggle(s: &mut State) {
    if s.task.aside == Some(Aside::Desktop) {
        s.task.aside = None;
    } else {
        (s.task.aside, s.beside) = (Some(Aside::Desktop), false);
    }
}

fn heard(ui: &mut Ui, answer: &Value, wake: huntaway_client::Wake) {
    ui.reason = answer["reason"].as_str().map(str::to_owned);
    if answer["unchanged"] == true {
        return;
    }
    let frame = &answer["frame"];
    let picture = frame["data"].as_str().and_then(base64::decode);
    ui.seen = Seen::deserialize(frame).ok().filter(|_| picture.is_some());
    match picture {
        Some(picture) => ui.film.put(picture, wake),
        None => ui.film = Film::default(),
    }
}

/// Looks at the desktop again when it is time. True when what shows changed.
pub fn follow(s: &mut State, now: i64, tx: &mut rune::Tx) -> bool {
    let wanted = s.open.clone().filter(|_| s.task.aside == Some(Aside::Desktop));
    if s.desk.task != wanted {
        s.desk = Ui { task: wanted, ..Ui::default() };
    }
    let Some(t) = s.desk.task.clone() else { return false };
    let mut changed = false;
    if let Some(answer) = s.desk.asked.as_mut().and_then(Pending::take) {
        let wake = s.wake();
        s.desk.asked = None;
        match answer {
            Ok(answer) => heard(&mut s.desk, &answer, wake),
            Err(why) => s.desk.reason = Some(why.text),
        }
        changed = true;
    }
    changed |= s.desk.film.turn().changed;
    if let Some(client) = s.client.as_ref().filter(|_| s.focused && s.desk.asked.is_none()) {
        if s.desk.ask_at <= now {
            let mut payload = json!({ "task_id": t.id });
            if let Some(hash) = s.desk.seen.as_ref().and_then(|seen| seen.hash.as_ref()) {
                payload["if_none_match"] = hash.as_str().into();
            }
            s.desk.asked = Some(client.call(&t.host, "desktop.frame", payload));
            s.desk.ask_at = now + LOOKS;
        }
        tx.wake_after(Duration::from_millis((s.desk.ask_at - now).max(1).unsigned_abs()));
    }
    changed
}

/// The button that shows it, beside a task's tabs, on a host whose agents may use its desktop.
pub fn button(s: &State, task: &model::Task) -> Option<El> {
    let on = s.task.aside == Some(Aside::Desktop);
    let label = if on { "Close the desktop view" } else { "What the agent sees on the host's desktop" };
    let button = || ui::icon_button("task/desktop", label, &icons::MONITOR, 28.0).a11y_selected(on);
    is_there(s, task).then(|| button().fill(if on { theme::raised() } else { Color::TRANSPARENT }).on_press(toggle))
}

/// It, in the room it is given.
pub fn view(s: &State, t: &TaskRef) -> El {
    let (ui_, seen) = (&s.desk, s.desk.seen.as_ref());
    let what = seen.map(|seen| match (seen.pid, seen.window_id) {
        (None, _) => "the whole desktop".to_owned(),
        (Some(pid), window) => format!("window {} of pid {pid}", window.map_or_else(|| "?".to_owned(), |w| w.to_string())),
    });
    let head = row()
        .key("desk/head")
        .w_full()
        .h(36.0)
        .items_center()
        .gap(8.0)
        .pl(12.0)
        .pr(6.0)
        .child(ui::icon(&icons::MONITOR, 13.0, theme::muted()))
        .child(text("Desktop").font(TextStyle::new(12.5, 600.0)).color(theme::fg()))
        .child(row().grow(1.0).min_w(0.0).children(what.map(|what| text(what).font(type_::SMALL).color(theme::muted()).truncate())))
        .child(ui::icon_button("desk/close", "Close the desktop view", &icons::X, 26.0).on_press(|s: &mut State| s.task.aside = None));
    let screen = col().key("desk/screen").w_full().grow(3.0).flex_basis(0.0).min_h(0.0).fill(Color::BLACK.alpha(0.4)).padding(8.0);
    let screen = match ui_.film.view() {
        Some(view) => {
            let view = view.role("img").label("What the agent sees").w_full().h_full().opacity(if ui_.reason.is_some() { 0.4 } else { 1.0 });
            let why = ui_.reason.as_ref().map(|why| {
                let said = text(why.clone()).font(type_::SMALL).color(Color::WHITE).wrap();
                row()
                    .key("desk/why")
                    .pin(Some(12.0), None, Some(12.0), Some(12.0))
                    .center()
                    .px(8.0)
                    .py(4.0)
                    .radius(4.0)
                    .fill(Color::BLACK.alpha(0.7))
                    .child(said)
            });
            screen.child(view).children(why)
        }
        None => {
            let why = ui_.reason.clone().unwrap_or_else(|| "Waiting for the desktop…".into());
            screen.center().child(text(why).font(type_::SMALL).color(theme::muted()).max_w(360.0).wrap())
        }
    };
    let did = s.read_as::<Did>(&t.host, "desktop.ops", json!({ "task_id": t.id }), Some(Duration::from_secs(3)));
    let did = did.is().map(|d| d.ops.clone()).unwrap_or_default();
    let one = |op: &Op| {
        let ink = match op.status.as_str() {
            "running" => theme::amber(),
            "ok" => theme::green(),
            "failed" => theme::red(),
            _ => theme::faint(),
        };
        let how = (op.status != "ok").then(|| text(format!("· {}", op.status)).font(type_::SMALL).color(theme::muted()));
        let line = row()
            .key(format!("desk/did/{}", op.id))
            .w_full()
            .items_start()
            .gap(8.0)
            .px(12.0)
            .py(4.0)
            .child(row().h(17.0).items_center().child(ui::dot(6.0, ink)))
            .child(row().grow(1.0).min_w(0.0).gap(5.0).child(text(op.summary.clone()).font(type_::SMALL).color(theme::fg()).shrink().wrap()).children(how))
            .child(text(ago(&op.created_at, s.now)).font(TextStyle::new(11.5, 400.0)).color(theme::faint()));
        match &op.result {
            Some(result) => line.help(result.clone()),
            None => line,
        }
    };
    let none = did.is_empty().then(|| row().key("desk/nothing").px(12.0).child(ui::prose("Nothing yet: its reads aren't listed, only what it does.")));
    let list = ui::scroller("desk/did")
        .w_full()
        .grow(2.0)
        .flex_basis(0.0)
        .min_h(0.0)
        .py(8.0)
        .child(row().key("desk/title").px(12.0).pb(4.0).child(ui::group("What it did")))
        .children(none)
        .children(did.iter().map(one));
    let all = col().grow(1.0).min_w(0.0).h_full().child(head).child(ui::line()).child(screen).child(ui::line().key("desk/line")).child(list);
    row().key("desk").w_full().h_full().child(el().w(1.0).h_full().fill(theme::line())).child(all)
}

/// A desktop that was seen, with no host behind it, for the scenes.
pub fn put(s: &mut State, t: &TaskRef, answer: &Value) {
    let mut ui = Ui { task: Some(t.clone()), ..Ui::default() };
    heard(&mut ui, answer, s.wake());
    s.desk = ui;
    s.task.aside = Some(Aside::Desktop);
}
