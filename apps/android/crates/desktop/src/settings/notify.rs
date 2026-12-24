//! How the person is told that a task needs them, here and on their other devices
//! (apps/web/src/components/layout/Notifications.tsx).

use std::collections::HashMap;

use huntaway_client::logic::kanban::time_ago;
use huntaway_client::logic::notify::{Event, Mode};
use rune::{El, col, row, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Heading, boxed, faint, group, help, panel as page};
use crate::action::{self, Action};
use crate::reads::Got;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

const EVENTS: &str = "Needs attention: its agent asks a question or for permission, or its run fails.\nReady to review: in review, once its automatic review passes (or with none to wait for).\nReady for merge: moved to Ready for merge.\nDone: merged, or moved to Done.";
const PROMPTS: [(&str, &str); 3] = [("off", "None"), ("assistant", "The assistant's"), ("all", "Every task's")];

/// What is pushed to a device (`PushEvents` in packages/contracts/src/push.ts).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Pushed {
    attention: bool,
    review: bool,
    merge: bool,
    done: bool,
    prompts: String,
    replies: bool,
    reports: bool,
}

type Flag = fn(&mut Pushed) -> &mut bool;
const FLAGS: [(&str, &str, Flag); 6] = [
    ("attention", "Needs attention", |e| &mut e.attention),
    ("review", "Ready to review", |e| &mut e.review),
    ("merge", "Ready for merge", |e| &mut e.merge),
    ("done", "Done", |e| &mut e.done),
    ("replies", "Assistant's replies", |e| &mut e.replies),
    ("reports", "Routine reports", |e| &mut e.reports),
];

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Device {
    id: String,
    kind: String,
    name: String,
    events: Pushed,
    created_at: String,
    last_sent_at: Option<String>,
    last_error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Info {
    subscriptions: Vec<Device>,
}

#[derive(Default)]
pub struct Ui {
    action: Action,
    /// The device that was sent a test.
    tested: Option<String>,
    /// What was picked for a device, until the host says the same.
    picked: HashMap<String, Pushed>,
}

fn act(s: &mut State, method: &'static str, id: &str) {
    let Some(host) = s.board.local_host_id.clone().filter(|_| !s.settings.push.action.busy()) else { return };
    s.settings.push.tested = None;
    let tested = (method == "hub.push.test").then(|| id.to_owned());
    action::run(
        s,
        &host,
        method,
        json!({ "id": id }),
        |s| &mut s.settings.push.action,
        move |s, answer, _| {
            if answer.is_some() {
                s.settings.push.tested = tested;
            }
            s.reread(&["hub.push.info"]);
        },
    );
}

fn set(s: &mut State, id: &str, events: Pushed) {
    let Some(host) = s.board.local_host_id.clone() else { return };
    let payload = json!({ "id": id, "events": events });
    s.settings.push.picked.insert(id.to_owned(), events);
    let id = id.to_owned();
    action::run(
        s,
        &host,
        "hub.push.update",
        payload,
        |s| &mut s.settings.push.action,
        move |s, answer, _| {
            if answer.is_none() {
                s.settings.push.picked.remove(&id);
            }
            s.reread(&["hub.push.info"]);
        },
    );
}

fn events_of(d: &Device, events: &Pushed) -> El {
    let flag = |(id, label, of): &(&'static str, &'static str, Flag)| {
        let mut next = events.clone();
        let now = of(&mut next);
        let on = *now;
        *now = !on;
        let to = d.id.clone();
        ui::check_box(format!("push/{}/{id}", d.id), label, on).on_press(move |s: &mut State| set(s, &to, next.clone()))
    };
    let (id, had) = (d.id.clone(), events.clone());
    let label = format!("Permission prompts pushed to {}", if d.name.is_empty() { "this device" } else { &d.name });
    let prompts = form::select(&format!("push/{}/prompts", d.id), &label, form::lines(&PROMPTS), &events.prompts, move |s, to| {
        set(s, &id, Pushed { prompts: to.to_owned(), ..had.clone() });
    });
    let words = text("Permission prompts").font(type_::NAV).color(theme::fg());
    row()
        .key("events")
        .role("group")
        .label(format!("Events pushed to {}", d.name))
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(14.0)
        .children(FLAGS.iter().map(flag))
        .child(row().key("prompts").items_center().gap(6.0).child(words).child(prompts.h(26.0).w(140.0)))
}

fn device(s: &State, d: &Device) -> El {
    let ui = &s.settings.push;
    let name = if d.name.is_empty() { "A device" } else { &d.name };
    let kind = if d.kind == "expo" { " · Huntaway app (its pushes wait for the app)" } else { "" };
    let sent = d.last_sent_at.as_ref().map_or_else(|| format!("added {}", time_ago(&d.created_at, s.now)), |at| format!("last sent {}", time_ago(at, s.now)));
    let (test, gone) = (d.id.clone(), d.id.clone());
    let look = Look { disabled: ui.action.busy(), ..Look::default() };
    let head = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(text(format!("{name}{kind}")).font(type_::NAV).color(theme::fg()).w(0.0).grow(1.0).truncate())
        .child(text(sent).font(type_::FAINT).color(theme::faint()))
        .child(
            ui::button(format!("push/{}/test", d.id), "Test", Kind::Ghost, look)
                .help("Send it a test notification")
                .on_press(move |s: &mut State| act(s, "hub.push.test", &test)),
        )
        .child(
            ui::icon_button(format!("push/{}/off", d.id), &format!("Stop pushing to {name}"), &icons::X, 24.0)
                .disabled(ui.action.busy())
                .on_press(move |s: &mut State| act(s, "hub.push.unsubscribe", &gone)),
        );
    let events = ui.picked.get(&d.id).unwrap_or(&d.events);
    col()
        .key(d.id.clone())
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(6.0)
        .child(head)
        .children((ui.tested.as_ref() == Some(&d.id)).then(|| faint("Sent.").key("sent")))
        .children(d.last_error.as_ref().map(|why| ui::error_text(&format!("The last push failed: {why}")).key("failed")))
        .child(events_of(d, events))
}

fn others(s: &State) -> El {
    let host = s.board.local_host_id.clone().unwrap_or_default();
    let mut body = match s.read_as::<Info>(&host, "hub.push.info", Value::Null, None) {
        Got::Asking => vec![ui::spinner(14.0, theme::faint())],
        Got::Refused(why) => vec![ui::error_text(&why).key("read")],
        Got::Is(info) if info.subscriptions.is_empty() => {
            vec![faint("No device has push on. Turn it on from the board on that device, or in the phone app.").key("none")]
        }
        Got::Is(info) => vec![boxed("push", info.subscriptions.iter().map(|d| device(s, d)).collect())],
    };
    body.extend(s.settings.push.action.error.as_deref().map(|why| ui::error_text(why).key("refused")));
    let said = "The board pushes notifications to the devices that turn this on, even while it isn't open on them: a phone, say. Tapping one opens the task. Each device picks its own events, whatever the settings above, and whose permission prompts it gets: a push names the tool, but not what it's run with.";
    group("Push to other devices", Some(said), body)
}

fn titled(title: &str, said: &'static str) -> El {
    row().items_center().gap(6.0).child(text(title.to_owned()).font(type_::NAV).color(theme::fg())).child(help(title, said))
}

pub fn panel(s: &State) -> El {
    let set = s.prefs.notify;
    let modes = Mode::ALL.map(|(id, label, _)| (id, label));
    let pick = form::segments("notify/mode", "Notify with", &modes, set.mode.id(), |s, to| {
        s.prefer(|p| p.notify.mode = Mode::named(to));
    });
    let look = Look { icon: Some(&icons::BELL), ..Look::default() };
    let trial = (set.mode != Mode::Off).then(|| ui::button("notify/try", "Try it", Kind::Secondary, look).on_press(crate::notify::try_it));
    let note = set.mode.shows().then(|| {
        let said = if s.notify.can || !s.launched {
            "This computer shows the board's notifications."
        } else if cfg!(target_os = "macos") {
            "macOS shows notifications only of an app that is installed. The sound and the count still work."
        } else {
            "Nothing on this computer shows notifications. The sound and the count still work."
        };
        faint(said).key("can")
    });
    let how = col()
        .key("how")
        .w_full()
        .gap(8.0)
        .child(titled("Notify with", "A notification of the system's, a sound, or both. Clicking the notification opens the task."))
        .child(row().w_full().items_center().gap(10.0).child(pick).children(trial))
        .children(note);
    let event = |e: Event| ui::check_box(format!("notify/{}", e.id()), e.label(), set.wants(e)).on_press(move |s: &mut State| s.prefer(|p| p.notify.turn(e)));
    let when = col()
        .key("when")
        .w_full()
        .gap(8.0)
        .child(titled("When a task", EVENTS))
        .child(row().role("group").label("When a task").w_full().flex_wrap().gap(18.0).children(Event::ALL.map(event)));
    let count = form::switch("notify/count", "Count the tasks that need attention in the window's title and on the app's badge", set.count, true)
        .on_press(|s: &mut State| s.prefer(|p| p.notify.count = !p.notify.count));
    let heading = Heading {
        title: "Notifications",
        about: "How this app tells you that a task needs you. Kept on this computer.".into(),
        help: Some("They come while the app is open. None do for the task that is open while its window has the keyboard, nor for one you moved yourself."),
        ..Heading::default()
    };
    page(heading, vec![how, when, count, others(s)])
}
