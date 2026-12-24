//! What an assistant does by itself, on a schedule or a webhook (apps/web/src/components/task/Routines.tsx and
//! RoutinesLeftBehind.tsx).

use huntaway_client::logic::automations::{Automation, Does, active, usd, when};
use huntaway_client::model::Task;
use rune::{El, TextEdit, Tx, col, row, spacer, text};
use serde_json::{Value, json};

use crate::action::Action;
use crate::automations::{self, Owner, Said};
use crate::reads::Got;
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

/// The routine that check-ins are.
const CHECK_IN: &str = "Check-in";

#[derive(Default)]
pub struct Ui {
    check_in: Option<CheckIn>,
}

/// The check-ins as they are set up.
struct CheckIn {
    times: TextEdit,
    days: Vec<String>,
    google: bool,
    adding: Action,
}

pub fn workdays() -> Vec<String> {
    ["mon", "tue", "wed", "thu", "fri"].map(str::to_owned).to_vec()
}

/// A card that sets up a routine with a schedule of its own.
pub struct Setup<'a> {
    pub key: &'static str,
    pub title: &'static str,
    pub about: String,
    /// Its schedule, and what else is asked.
    pub asks: Vec<El>,
    pub does: &'static str,
    pub ready: bool,
    pub adding: &'a Action,
}

pub fn setup(it: Setup<'_>, go: impl Fn(&mut State) + 'static, cancel: Option<fn(&mut State)>) -> El {
    let look = Look { busy: it.adding.busy(), disabled: !it.ready, icon: None };
    let add = ui::button(format!("{}/add", it.key), it.does, Kind::Primary, look).on_press(move |s: &mut State| go(s));
    let cancel = cancel.map(|cancel| ui::button(format!("{}/cancel", it.key), "Cancel", Kind::Ghost, Look::default()).on_press(move |s: &mut State| cancel(s)));
    col()
        .key(it.key)
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .radius(12.0)
        .border(1.0, theme::line())
        .child(text(it.title).font(type_::BUTTON).color(theme::fg()))
        .child(ui::prose(it.about))
        .children(it.asks)
        .child(row().key("does").gap(8.0).child(add).children(cancel))
        .children(it.adding.error.as_deref().map(|why| ui::error_text(why).key("why")))
}

/// When it runs: its times and its days.
pub fn schedule(times: El, days: El) -> El {
    let word = |said: &'static str| text(said).font(type_::NAV).color(theme::muted());
    row().key("schedule").w_full().flex_wrap().items_center().gap(8.0).child(word("At")).child(times).child(word("on")).child(days)
}

fn check_in(s: &mut State) -> Option<&mut CheckIn> {
    s.task.routines.check_in.as_mut()
}

/// The times of a field, those between commas that say something.
fn times(said: &TextEdit) -> Vec<String> {
    said.text.split(',').map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned).collect()
}

fn check_ins(s: &State, it: &CheckIn, host: &str, profile: &str) -> El {
    let connected = s.read(host, "assistant.google", json!({ "profile_id": profile }), None).value().is_some_and(|g| g["connected"] == true);
    let field = form::input("check-in/times", "Times", "11:00, 16:30", &it.times)
        .on_edit_opt(rune::edit_access_opt(|s: &mut State| check_in(s).map(|c| &mut c.times)))
        .w(160.0);
    let days = form::days("check-in/days", &it.days, |s| check_in(s).map(|c| &mut c.days));
    let google = connected.then(|| {
        ui::check_box("check-in/google", "Look at today's mail and calendar too (Google)", it.google).on_press(|s: &mut State| {
            if let Some(c) = check_in(s) {
                c.google = !c.google;
            }
        })
    });
    let about = format!(
        "At these times your assistant looks over your boards (what needs you, what's ready to review, your tracked work and routines) and messages you only if \
         something needs you; otherwise it stays quiet. It skips a check-in while you're talking to it (a message in the last 20 minutes). It's a routine called \
         {CHECK_IN}, which you can change like any other."
    );
    let it = Setup {
        key: "check-in",
        title: "Check-ins",
        about,
        asks: std::iter::once(schedule(field, days)).chain(google).collect(),
        does: "Add check-ins",
        ready: !times(&it.times).is_empty() && !it.days.is_empty(),
        adding: &it.adding,
    };
    let (host, profile) = (host.to_owned(), profile.to_owned());
    let go = move |s: &mut State| {
        let (Some(c), Some(t)) = (s.task.routines.check_in.as_ref(), s.open.clone()) else { return };
        let payload = json!({ "profile_id": profile, "times": times(&c.times), "weekdays": c.days, "google": connected && c.google });
        call(
            s,
            &TaskRef { host: host.clone(), ..t },
            "assistant.addCheckIn",
            payload,
            |s| check_in(s).map(|c| &mut c.adding),
            |s, done| {
                if done {
                    s.task.routines.check_in = None;
                }
            },
        );
    };
    setup(it, go, Some(|s| s.task.routines.check_in = None))
}

fn detail(a: &Automation) -> String {
    let own = matches!(&a.action, Does::MessageAssistant { mode, .. } if mode == "thread");
    let place = if own { "in the assistant's thread" } else { "in a fresh thread" };
    let hours = a.active_hours.as_ref().map(|h| format!("active {}", active(h)));
    let check = a.precheck.as_ref().filter(|p| !p.is_empty()).map(|_| "with a precheck".to_owned());
    let guards: Vec<String> = hours.into_iter().chain(check).collect();
    if guards.is_empty() { place.into() } else { format!("{place} · {}", guards.join(", ")) }
}

fn costs(a: &Automation) -> El {
    let line = |said: String| text(said).font(type_::FAINT).color(theme::faint());
    let of = a.budget_usd.filter(|b| *b > 0.0).map_or_else(String::new, |b| format!(" of {}", usd(b)));
    col()
        .items_end()
        .help("What its runs cost today, and all its runs kept")
        .child(line(format!("{} today{of}", usd(a.cost_today_usd))))
        .child(line(format!("{} in all", usd(a.cost_usd))))
}

pub fn tab(s: &State, task: &Task) -> El {
    let owner = Owner { host: task.host_id.clone(), profile: task.profile_id.clone(), project: None };
    let got = automations::list(s, &owner);
    let list = got.is();
    let none = list.is_some_and(|l| l.automations.is_empty());
    let checks = s.experiment("check_ins") && list.is_some_and(|l| l.automations.iter().all(|a| a.name != CHECK_IN));
    let set_up = s.task.routines.check_in.as_ref().filter(|_| checks);
    let plus = |key: &str, title: &str| ui::button(key, title, Kind::Secondary, Look { icon: Some(&icons::PLUS), ..Look::default() }).h(28.0);
    let add = (checks && set_up.is_none()).then(|| {
        plus("routines/check-ins", "Add check-ins").on_press(|s: &mut State, tx: &mut Tx| {
            s.task.routines.check_in = Some(CheckIn { times: TextEdit::new("11:00, 16:30"), days: workdays(), google: false, adding: Action::default() });
            tx.focus_when_shown("check-in/times", false);
        })
    });
    let to = owner.clone();
    let new = plus("routines/new", "New routine").on_press(move |s: &mut State, tx: &mut Tx| automations::edit(s, to.clone(), None, tx));
    let about = "Routines wake your assistant on a schedule or a webhook. By default each run works in a thread of its own and posts a report here, or stays \
                 quiet when there's nothing new. Ask the assistant to set one up, or add one yourself.";
    let head = row().key("head").w_full().items_center().gap(12.0).child(ui::prose(about).w(0.0).grow(1.0)).children(add).child(new);
    let row_of = |a: &Automation, l: &huntaway_client::logic::automations::Automations| {
        let last = a.last_run.as_ref().filter(|r| r.status != "ok").and_then(|r| r.detail.as_deref());
        let said = Said {
            owner: &owner,
            zone: &l.time_zone,
            detail: detail(a),
            aside: Some(costs(a)),
            last: last.map(|d| d.strip_prefix("Skipped: ").unwrap_or(d).to_owned()),
            off: "Paused",
            gone: format!("Delete the routine \"{}\"? Its run history goes with it; its reports stay in the thread.", a.name),
        };
        automations::line(s, a, said)
    };
    let lines = list.filter(|l| !l.automations.is_empty()).map(|l| {
        let mut all = col().key("list").w_full().radius(12.0).border(1.0, theme::line());
        for (i, a) in l.automations.iter().enumerate() {
            all = all.children((i > 0).then(|| ui::line().key(format!("between/{i}")))).child(row_of(a, l));
        }
        all
    });
    let empty = none.then(|| {
        let said = "No routines yet. Try asking the assistant: \"Every weekday at 8, check my inbox.\"";
        col().key("none").w_full().center().padding(24.0).radius(12.0).border(1.0, theme::line()).child(ui::prose(said).align(rune::Align::Center))
    });
    let asking = matches!(got, Got::Asking).then(|| row().key("asking").w_full().center().padding(24.0).child(ui::spinner(16.0, theme::faint())));
    let why = s.automations.error.as_deref().or(got.refused()).map(|why| ui::error_text(why).key("why"));
    let page = col()
        .w_full()
        .max_w(880.0)
        .padding(24.0)
        .gap(16.0)
        .child(head)
        .children(set_up.map(|it| check_ins(s, it, &owner.host, &owner.profile)))
        .children(why)
        .children(lines)
        .children(asking)
        .children(left_behind(s, &owner))
        .children(empty);
    ui::scroller("routines").h_full().items_center().child(page)
}

/// Those on the board's own host, from before the assistant ran on another: they don't run while it does.
fn left_behind(s: &State, owner: &Owner) -> Option<El> {
    let hub = s.board.hosts.iter().find(|h| h.local && h.id != owner.host)?;
    let name = &s.board.profiles.iter().find(|p| p.host_id == owner.host && p.id == owner.profile)?.name;
    let theirs = |p: &&huntaway_client::model::Profile| p.host_id == hub.id && p.name == *name && p.assistant_host.as_ref() == Some(&owner.host);
    let of = Owner { host: hub.id.clone(), profile: s.board.profiles.iter().find(theirs)?.id.clone(), project: None };
    let got = automations::list(s, &of);
    let l = got.is().filter(|l| !l.automations.is_empty())?;
    let here = s.host(&owner.host).map_or(owner.host.as_str(), |h| &h.name);
    let (stay, run) = match l.automations.len() {
        1 => ("This routine stays".to_owned(), "doesn't"),
        n => (format!("These {n} routines stay"), "don't"),
    };
    let said = format!(
        "{stay} on {}, where your assistant ran before, and {run} run while it's on {here}. Add the ones you want again here, and delete them there.",
        hub.name
    );
    let one = |a: &Automation| {
        let (of, routine) = (hub.id.clone(), a.clone());
        let body = format!("Delete the routine \"{}\" on {}? Its run history goes with it.", a.name, hub.name);
        let drop = ui::icon_button(format!("left/{}/delete", a.id), &format!("Delete {} on {}", a.name, hub.name), &icons::TRASH_2, 24.0)
            .on_press(move |s: &mut State| automations::ask_delete(s, &of, &routine, body.clone(), "routine"));
        let small = |said: String, ink| text(said).font(type_::SMALL).color(ink);
        row()
            .key(format!("left/{}", a.id))
            .w_full()
            .items_center()
            .gap(6.0)
            .child(small(a.name.clone(), theme::fg()))
            .child(small(format!("· {}", when(&a.trigger, &l.time_zone, &s.zone)), theme::faint()).shrink().truncate())
            .child(spacer().key("space"))
            .child(drop)
    };
    let all = l.automations.iter().map(one);
    Some(col().key("left-behind").w_full().padding(14.0).gap(6.0).radius(12.0).border(1.0, theme::line()).child(ui::prose(said)).children(all))
}

/// Sets up the check-ins, for a scene.
pub fn put(s: &mut State) {
    s.task.routines.check_in = Some(CheckIn { times: TextEdit::new("11:00, 16:30"), days: workdays(), google: false, adding: Action::default() });
}

/// Calls `method`, for the open task's tab: `then` runs with the answer only while that task is open.
pub fn call(
    s: &mut State,
    t: &TaskRef,
    method: &'static str,
    payload: Value,
    at: fn(&mut State) -> Option<&mut Action>,
    then: impl FnOnce(&mut State, bool) + 'static,
) {
    let Some(client) = s.client.clone() else { return };
    let Some(action) = at(s).filter(|a| !a.busy()) else { return };
    action.begin();
    let t = t.clone();
    s.when(client.call(&t.host, method, payload), move |s, answer, _| {
        s.reread(&["automations.list", "automations.runs", "tasks.document"]);
        if s.open.as_ref() != Some(&t) {
            return;
        }
        let why = answer.err().map(|why| why.text);
        let done = why.is_none();
        if let Some(action) = at(s) {
            action.end(why);
        }
        then(s, done);
    });
}
