//! What an assistant writes each morning, and what is thought of its items (apps/web/src/components/task/Brief.tsx).
//! Rune draws no HTML, so its text is drawn here, and the browser shows the page itself.

use std::time::Duration;

use huntaway_client::logic::automations::{Automation, until, when};
use huntaway_client::model::Task;
use rune::{Color, El, TextEdit, col, edit_access_opt, row, spacer, text};
use rune_kit::{Menu, MenuItem};
use serde::Deserialize;
use serde_json::json;

use crate::action::Action;
use crate::automations::{self, Owner};
use crate::composer::{menu, select};
use crate::document::{self, Paged};
use crate::frame::{self, Ground};
use crate::reads::Got;
use crate::routines::{self, Setup, workdays};
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

/// The routine that writes it.
const NAME: &str = "Morning brief";
const EVERY: Duration = Duration::from_secs(15);
const ITEMS: f32 = 288.0;
/// From which width on its items stand beside it.
const BESIDE: f32 = 760.0;
const TEXT: f32 = 760.0;

/// The answer of `tasks.document` for a brief.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Brief {
    versions: Vec<Version>,
    version: Option<u64>,
    content: Option<String>,
    items: Vec<Item>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Version {
    version: u64,
    created_at: String,
}

/// Something of a brief that can be rated.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Item {
    kind: String,
    topic: String,
    title: String,
}

impl Item {
    fn key(&self) -> String {
        format!("{}:{}", self.kind, self.topic).to_lowercase()
    }

    fn kind(&self) -> &str {
        match self.kind.as_str() {
            "calendar" => "Calendar",
            "mail" => "Mail",
            "drive" => "Drive",
            "board" => "Board",
            "other" => "Other",
            kind => kind,
        }
    }
}

pub struct Ui {
    /// The day that was picked, by its version; the latest without it.
    picked: Option<u64>,
    /// Why the last rating wasn't kept.
    error: Option<String>,
    page: Paged<Brief>,
    time: TextEdit,
    days: Vec<String>,
    adding: Action,
}

impl Default for Ui {
    fn default() -> Self {
        Self { picked: None, error: None, page: Paged::default(), time: TextEdit::new("07:30"), days: workdays(), adding: Action::default() }
    }
}

fn read(s: &State, t: &TaskRef) -> Got<Brief> {
    let mut payload = json!({ "id": t.id, "label": "brief" });
    if let Some(version) = s.task.brief.picked {
        payload["version"] = version.into();
    }
    s.read_as(&t.host, "tasks.document", payload, Some(EVERY))
}

/// How `item` was rated on this computer: `up`, `down` or not at all.
fn rated<'a>(s: &'a State, t: &TaskRef, key: &str) -> Option<&'a str> {
    s.prefs.rated.get(&at(t))?.get(key).map(String::as_str)
}

fn at(t: &TaskRef) -> String {
    format!("{}:{}", t.host, t.id)
}

fn keep(s: &mut State, t: &TaskRef, key: &str, rating: Option<&str>) {
    let at = at(t);
    s.prefer(|p| {
        let all = p.rated.entry(at).or_default();
        match rating {
            Some(rating) => drop(all.insert(key.to_owned(), rating.to_owned())),
            None => drop(all.remove(key)),
        }
    });
}

fn rate(s: &mut State, t: &TaskRef, profile: &str, item: &Item, pressed: &'static str) {
    let Some(client) = s.client.clone() else { return };
    let key = item.key();
    let before = rated(s, t, &key).map(str::to_owned);
    let to = (before.as_deref() != Some(pressed)).then_some(pressed);
    keep(s, t, &key, to);
    let payload = json!({ "profile_id": profile, "rating": to.unwrap_or("clear"), "kind": item.kind, "topic": item.topic, "text": item.title });
    let t = t.clone();
    s.when(client.call(&t.host, "assistant.briefFeedback", payload), move |s, answer, _| {
        let why = answer.err().map(|why| format!("That rating wasn't saved: {}", why.text));
        // Unless it was rated again since.
        if why.is_some() && rated(s, &t, &key) == to {
            keep(s, &t, &key, before.as_deref());
        }
        match why {
            why if s.open.as_ref() == Some(&t) => s.task.brief.error = why,
            Some(why) => s.say(why),
            None => {}
        }
    });
}

pub fn tab(s: &State, t: &TaskRef, task: &Task, width: f32) -> El {
    let owner = Owner { host: t.host.clone(), profile: task.profile_id.clone(), project: None };
    let list = automations::list(s, &owner);
    let routine = list.is().and_then(|l| l.automations.iter().find(|a| a.name == NAME));
    let got = read(s, t);
    let doc = got.is();
    let why = s.task.brief.error.as_deref().or(s.automations.error.as_deref()).or(got.refused()).or(list.refused());
    let shell = col()
        .key("brief")
        .w_full()
        .h_full()
        .child(bar(s, t, doc.map(|d| &**d), routine, &list))
        .children(why.map(|why| col().key("why").w_full().px(16.0).py(8.0).child(ui::error_text(why))));
    let body = |e: El| col().key("brief/body").w_full().grow(1.0).min_h(0.0).child(e);
    let shell = |e: El| shell.child(body(e));
    let doc = match &got {
        Got::Asking => return shell(col().w_full().h_full().center().child(ui::spinner(16.0, theme::faint()))),
        // It says why above.
        Got::Refused(_) => return shell(col()),
        Got::Is(doc) => doc,
    };
    let Some(content) = &doc.content else {
        let inside = match (list.is(), routine) {
            (None, _) => None,
            (Some(l), Some(a)) => {
                let runs = when(&a.trigger, &l.time_zone, &s.zone);
                let runs = runs.strip_prefix("At").map_or(runs.clone(), |rest| format!("at{rest}"));
                Some(ui::prose(format!("No brief yet. {} runs {runs}: press Run now for one today.", a.name)).align(rune::Align::Center))
            }
            (Some(_), None) => Some(set_up(s, t, &owner)),
        };
        return shell(ui::scroller("brief/none").h_full().items_center().child(col().w_full().max_w(560.0).px(24.0).py(40.0).children(inside)));
    };
    let beside = width >= BESIDE;
    let room = if beside { width - ITEMS - 1.0 } else { width };
    let inner = room.min(TEXT + 48.0) - 48.0;
    let page = s.task.brief.page.of(doc, content);
    let (name, to) = (format!("{}-brief-{}", t.id, doc.version.unwrap_or_default()), content.clone());
    let open = ui::button("brief/open", "Open in the browser", Kind::Secondary, Look { icon: Some(&icons::EXTERNAL_LINK), ..Look::default() })
        .h(26.0)
        .on_press(move |s: &mut State| frame::open(s, &name, NAME, &to, Ground::Own));
    let more = row()
        .key("brief/more")
        .w_full()
        .items_center()
        .gap(12.0)
        .child(text("Its text; the browser shows the page as it was made.").font(type_::SMALL).color(theme::faint()).w(0.0).grow(1.0).wrap())
        .child(open);
    let words = col().key("page").w(inner).gap(10.0).child(more).children(document::blocks(s, &page.blocks, "brief", inner));
    let empty = page.blocks.is_empty().then(|| ui::prose("There is no text in this page."));
    let page = ui::scroller("brief/page").role("document").label(NAME).selection_group(true).items_center();
    let items = items(s, t, task, &doc.items);
    if beside {
        let page = page.w(room).h_full().child(words.children(empty).py(20.0));
        let side = ui::scroller("brief/items").w(ITEMS).h_full().padding(16.0).child(items);
        return shell(row().w_full().h_full().child(page).child(col().w(1.0).h_full().fill(theme::line())).child(side));
    }
    shell(page.h_full().child(words.children(empty).pt(20.0).pb(8.0)).child(col().w(inner).pb(20.0).child(items)))
}

fn bar(s: &State, t: &TaskRef, doc: Option<&Brief>, routine: Option<&Automation>, list: &Got<huntaway_client::logic::automations::Automations>) -> El {
    let latest = doc.and_then(|d| d.versions.last());
    let shown = doc.and_then(|d| d.versions.iter().find(|v| Some(v.version) == d.version)).or(latest);
    let to = t.clone();
    let day = shown.map(|v| {
        select("brief/days-trigger".into(), "Day", &day_of(s, v, latest), None)
            .help("One for each day it was written")
            .on_press(move |s: &mut State| s.over = Some(Over::Briefs(to.clone())))
    });
    let small = |said: String, ink: Color| text(said).font(type_::SMALL).color(ink);
    let working = routine.and_then(|a| a.last_run.as_ref()).and_then(|r| r.task.as_ref()).is_some_and(|t| t.running);
    let writing = working
        .then(|| row().key("writing").items_center().gap(6.0).child(ui::spinner(11.0, theme::sky())).child(small("Writing today's…".into(), theme::sky())));
    let next = routine.map(|a| {
        let zone = list.is().map(|l| l.time_zone.clone()).unwrap_or_default();
        match &a.next_run_at {
            _ if !a.enabled => "Paused".into(),
            // Its day is only said when that isn't clear from how long it is.
            Some(at) => format!("Next {} ({})", until(at, s.now), s.zone.time(at)),
            None => when(&a.trigger, &zone, &s.zone),
        }
    });
    let run = routine.map(|a| {
        let (host, id) = (t.host.clone(), a.id.clone());
        let look = Look { icon: Some(&icons::PLAY), busy: automations::is_starting(s, &a.id), disabled: working };
        ui::button("brief/run", "Run now", Kind::Ghost, look).h(24.0).px(8.0).help("Write today's brief now").on_press(move |s: &mut State| {
            automations::run(s, &host, &id);
        })
    });
    row()
        .key("brief/bar")
        .w_full()
        .h(40.0)
        .px(16.0)
        .items_center()
        .gap(8.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::line())
        .child(ui::icon(&icons::NEWSPAPER, 12.0, theme::accent()))
        .child(text("Brief").font(type_::BUTTON).color(theme::accent()))
        .children(day)
        .children(writing)
        .child(spacer().key("space"))
        .children(next.map(|n| small(n, theme::faint()).key("next")))
        .children(run)
}

fn day_of(s: &State, v: &Version, latest: Option<&Version>) -> String {
    let last = if latest.is_some_and(|l| l.version == v.version) { " (latest)" } else { "" };
    format!("{}{last}", s.zone.day(&v.created_at))
}

/// The days it was written on, the newest first.
pub fn days_menu(s: &State, t: &TaskRef, layer: &mut Vec<El>) {
    let got = read(s, t);
    let Some(doc) = got.is() else { return };
    let latest = doc.versions.last();
    let line = |v: &Version| {
        let to = latest.is_none_or(|l| l.version != v.version).then_some(v.version);
        MenuItem::new(day_of(s, v, latest)).key(format!("brief/{}", v.version)).radio(Some(v.version) == doc.version).on_select_tx(
            move |s: &mut State, _: &mut rune::Tx| {
                s.over = None;
                s.task.brief.picked = to;
            },
        )
    };
    menu(doc.versions.iter().rev().map(line).fold(Menu::new("brief/days").label("Day").min_width(180.0), Menu::item), layer);
}

fn items(s: &State, t: &TaskRef, task: &Task, all: &[Item]) -> El {
    let about = "Rate its items: more like this, or less. Each rating is a line in your assistant's memory, by the topic shown.";
    let none = all.is_empty().then(|| form::note("This brief has no items to rate.").key("none"));
    let one = |(i, item): (usize, &Item)| {
        let now = rated(s, t, &item.key());
        let thumb = |pressed: &'static str, word: &str, glyph, ink: Color| {
            let (on, to, profile, item) = (now == Some(pressed), t.clone(), task.profile_id.clone(), item.clone());
            ui::tap(format!("brief/item/{i}/{pressed}"), format!("{word} like this: {}", item.topic))
                .a11y_selected(on)
                .center()
                .size(24.0, 24.0)
                .radius(5.0)
                .fill(if on { ink.alpha(0.18) } else { Color::TRANSPARENT })
                .hover(theme::hover())
                .help(format!("{word} like this: {}", item.topic))
                .child(ui::icon(glyph, 13.0, if on { ink } else { theme::faint() }))
                .on_press(move |s: &mut State| rate(s, &to, &profile, &item, pressed))
        };
        let words = col().w(0.0).grow(1.0).child(text(item.title.clone()).font(type_::SMALL).color(theme::fg()).w_full().wrap()).child(form::note(&format!(
            "{} · {}",
            item.kind(),
            item.topic
        )));
        row().key(format!("item/{i}")).w_full().items_start().gap(2.0).child(words).child(thumb("up", "More", &icons::THUMBS_UP, theme::green())).child(thumb(
            "down",
            "Less",
            &icons::THUMBS_DOWN,
            theme::red(),
        ))
    };
    let all = all.iter().enumerate().map(one);
    col().key("items").role("group").label("Rate the brief's items").w_full().gap(10.0).child(form::note(about).key("about")).children(none).children(all)
}

fn set_up(s: &State, t: &TaskRef, owner: &Owner) -> El {
    let ui = &s.task.brief;
    let time = form::input("brief/time", "Time", "07:30", &ui.time).on_edit_opt(edit_access_opt(|s: &mut State| Some(&mut s.task.brief.time))).w(80.0);
    let days = form::days("brief/weekdays", &ui.days, |s| Some(&mut s.task.brief.days));
    let about = "Each morning your assistant reads today's calendar, unread and starred mail, Drive files changed lately and what's waiting for you on the \
                 board, writes a brief here, and sends you a short summary. Rate its items, and later briefs follow your ratings. It needs Google (Settings → \
                 Assistant) for mail, calendar and Drive; it only reads and drafts.";
    let it = Setup {
        key: "brief/setup",
        title: "A morning brief",
        about: about.into(),
        asks: vec![routines::schedule(time, days)],
        does: "Add the morning brief",
        ready: !ui.time.text.trim().is_empty() && !ui.days.is_empty(),
        adding: &ui.adding,
    };
    let (t, profile) = (t.clone(), owner.profile.clone());
    let go = move |s: &mut State| {
        let payload = json!({ "profile_id": profile, "time": s.task.brief.time.text.trim(), "weekdays": s.task.brief.days });
        routines::call(s, &t, "assistant.addBrief", payload, |s| Some(&mut s.task.brief.adding), |_, _| {});
    };
    routines::setup(it, go, None)
}
