//! A profile's pens: the tabs over its board, a card's label, and what is done with them
//! (apps/web/src/components/board/Pens.tsx).

use std::sync::Arc;

use huntaway_client::logic::kanban::{Scope, can_run_agents, is_archived};
use huntaway_client::logic::pens::{self, COLORS, Tab};
use huntaway_client::model::{Pen, Task};
use rune::{Align, Color, El, Icon, PayloadHover, PayloadHoverPhase, PointerPress, Side, Tx, el, row, spacer, text};
use rune_kit::{Menu, MenuItem};
use serde_json::{Value, json};

use crate::board::Seen;
use crate::dialogs::{self, Ask, menu_icon};
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::{icons, ui};

/// What a profile's board shows of its pens' tasks, where a pen's key would be kept.
const ACTIVE: &str = " active";
const INACTIVE: &str = " inactive";

/// Which of a board's tasks are shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Shows {
    #[default]
    All,
    /// Those of a pen, by its place among the tabs.
    Pen(usize),
    /// Those of several pens, each in a lane of its own.
    Lanes(Vec<usize>),
}

/// The pens of the board that is shown, if it is a profile's, and which of them it has.
pub fn shown(s: &State) -> (Vec<Tab>, Shows) {
    let Some(Scope::Profile(name)) = s.scope() else { return (Vec::new(), Shows::All) };
    let tabs = pens::tabs(&s.board, &name);
    let of = |active: bool| tabs.iter().enumerate().filter(|(_, t)| t.active == active).map(|(i, _)| i).collect();
    let shows = match s.prefs.pen.get(&name).map(String::as_str) {
        Some(ACTIVE) if !tabs.is_empty() => Shows::Lanes(of(true)),
        Some(INACTIVE) if !tabs.is_empty() => Shows::Lanes(of(false)),
        Some(key) => tabs.iter().position(|t| t.key == key).map_or(Shows::All, Shows::Pen),
        None => Shows::All,
    };
    (tabs, shows)
}

/// The name of the pen whose board is shown.
pub fn shown_name(s: &State) -> Option<String> {
    let Some(Scope::Profile(_)) = s.scope() else { return None };
    let (tabs, Shows::Pen(at)) = shown(s) else { return None };
    tabs.get(at).map(|t| t.name.clone())
}

/// The shown profile's pen of this key.
pub fn tab(s: &State, key: &str) -> Option<Tab> {
    pens::tabs(&s.board, s.profile()?).into_iter().find(|t| t.key == key)
}

fn live(s: &State) -> Vec<Arc<Task>> {
    let tasks = s.scope().map_or_else(Vec::new, |scope| scope.tasks(&s.board));
    tasks.into_iter().filter(|t| !is_archived(t, s.now)).collect()
}

pub fn count(s: &State, tab: &Tab) -> usize {
    live(s).iter().filter(|t| tab.has(t)).count()
}

pub fn color(at: usize) -> Color {
    Color::srgb(COLORS[at].1[0])
}

fn pick(s: &mut State, key: &str) {
    let Some(profile) = s.profile().map(str::to_owned) else { return };
    s.kanban.picked.clear();
    s.prefer(|p| {
        if key.is_empty() {
            p.pen.remove(&profile)
        } else {
            p.pen.insert(profile, key.to_owned())
        };
    });
}

fn call(s: &mut State, host: &str, method: &str, payload: Value, then: impl FnOnce(&mut State, Value) + 'static) {
    let Some(client) = s.client.clone() else { return };
    s.when(client.call(host, method, payload), move |s, answer, _| match answer {
        Ok(answer) => then(s, answer),
        Err(why) => s.kanban.error = Some(why.text),
    });
}

/// Puts tasks in the pen called `name`, or takes them out of theirs.
pub fn put(s: &mut State, tasks: &[TaskRef], name: Option<&str>) {
    for t in tasks {
        let Some(task) = s.task(t).filter(|t| pens::can_pen(t)) else { continue };
        let pen = name.map(|name| pens::pen_named(&s.board, task, name));
        let there = match pen {
            None => task.pen_id.is_none(),
            Some(pen) => pen.is_some_and(|p| Some(&p.id) == task.pen_id.as_ref()),
        };
        if !there {
            s.update_task(t, json!({ "pen": name }));
        }
    }
    s.kanban.picked.clear();
}

/// The host a profile's new pen and its pens' thread are on, with the profile's id there.
fn home(s: &State) -> Option<(String, String)> {
    let name = s.profile()?;
    let of = |p: &&huntaway_client::model::Profile| p.name == name && s.host(&p.host_id).is_some_and(|h| h.connected);
    let mut there = s.board.profiles.iter().filter(of);
    let local = s.board.local_host_id.as_deref();
    let first = there.clone().find(|p| Some(p.host_id.as_str()) == local).or_else(|| there.next())?;
    Some((first.host_id.clone(), first.id.clone()))
}

const NOWHERE: &str = "No host with this profile is connected";

pub fn create(s: &mut State, name: &str) {
    let Some((host, profile)) = home(s) else {
        s.kanban.error = Some(NOWHERE.into());
        return;
    };
    let key = pens::key(name);
    call(s, &host, "pens.create", json!({ "pen": { "profile_id": profile, "name": name } }), move |s, _| pick(s, &key));
}

fn change(s: &mut State, tab: &Tab, patch: &Value) {
    for pen in &tab.pens {
        call(s, &pen.host_id, "pens.update", json!({ "id": pen.id, "patch": patch }), |_, _| {});
    }
}

fn is_picked(s: &State, key: &str) -> bool {
    s.profile().and_then(|p| s.prefs.pen.get(p)).is_some_and(|k| k == key)
}

pub fn rename(s: &mut State, key: &str, name: &str) {
    let Some(tab) = tab(s, key).filter(|t| t.name != name) else { return };
    change(s, &tab, &json!({ "name": name }));
    if is_picked(s, key) {
        pick(s, &pens::key(name));
    }
}

pub fn delete(s: &mut State, key: &str) {
    let Some(tab) = tab(s, key) else { return };
    for Pen { host_id, id, .. } in &tab.pens {
        call(s, host_id, "pens.delete", json!({ "id": id }), |_, _| {});
    }
    if is_picked(s, key) {
        pick(s, "");
    }
}

fn step(s: &mut State, key: &str, by: isize) {
    let Some(tabs) = s.profile().map(|p| pens::tabs(&s.board, p)) else { return };
    let Some(at) = tabs.iter().position(|t| t.key == key) else { return };
    for (pen, index) in pens::moved(&tabs, &tabs[at], at.saturating_add_signed(by)) {
        call(s, &pen.host_id, "pens.update", json!({ "id": pen.id, "patch": { "index": index } }), |_, _| {});
    }
}

/// Opens the thread that `method` makes or finds.
fn open_thread(s: &mut State, host: &str, method: &str, payload: Value) {
    let at = host.to_owned();
    call(s, host, method, payload, move |s, answer| {
        if let Some(id) = answer["id"].as_str() {
            s.open_task(TaskRef { host: at, id: id.to_owned() });
        }
    });
}

fn open_pen_thread(s: &mut State, tab: &Tab) {
    let pen = tab.first(s.board.local_host_id.as_deref()).clone();
    open_thread(s, &pen.host_id, "pens.penThread", json!({ "id": pen.id }));
}

/// The pen a task is in, as its profile's board has it, and that profile.
fn of_task(s: &State, t: &Task) -> Option<(Tab, String)> {
    t.pen_id.as_ref()?;
    let profile = s.board.profiles.iter().find(|p| p.host_id == t.host_id && p.id == t.profile_id)?;
    pens::tabs(&s.board, &profile.name).into_iter().find(|tab| tab.has(t)).map(|tab| (tab, profile.name.clone()))
}

/// The pen's name on top of a card that is in one. A click shows the pen's board.
pub fn label(s: &State, t: &Task) -> Option<El> {
    let (tab, profile) = of_task(s, t)?;
    let [base, light, dark] = COLORS[tab.color].1.map(Color::srgb);
    let ink = if theme::dark() { dark } else { light };
    let key = tab.key.clone();
    let chip = ui::tap(format!("card/{}/{}/pen", t.host_id, t.id), format!("The {} pen", tab.name))
        .h(16.0)
        .px(6.0)
        .gap(4.0)
        .ml(8.0)
        .corners([6.0, 6.0, 0.0, 0.0])
        .fill(base.alpha(0.16))
        .hover_brightness(1.25)
        .help(format!("In the {} pen: click to open its tab", tab.name))
        .child(ui::icon(&icons::FENCE, 10.0, ink))
        .child(text(tab.name).font(type_::FAINT).color(ink).shrink().truncate());
    let chip = chip.on_press(move |s: &mut State| {
        s.show(Scope::Profile(profile.clone()));
        pick(s, &key);
    });
    Some(row().key("in-pen").w_full().child(chip))
}

/// The pens in a card's menu. Those of several picked tasks go together.
pub fn menu_items(s: &State, t: &TaskRef) -> Vec<MenuItem> {
    let Some(task) = s.task(t).filter(|t| pens::can_pen(t)) else { return Vec::new() };
    let among = s.kanban.picked.len() > 1 && s.kanban.picked.contains(t);
    let targets = if among { s.kanban.picked.clone() } else { vec![t.clone()] };
    let suffix = if among { format!(" ({} picked)", targets.len()) } else { String::new() };
    let profile = s.board.profiles.iter().find(|p| p.host_id == task.host_id && p.id == task.profile_id);
    let tabs = profile.map_or_else(Vec::new, |p| pens::tabs(&s.board, &p.name));
    let now = tabs.iter().find(|tab| tab.has(task)).cloned();
    let puts = |name: Option<String>| {
        let targets = targets.clone();
        move |s: &mut State, tx: &mut Tx| {
            s.close_over(tx);
            put(s, &targets, name.as_deref());
        }
    };
    let mut all: Vec<MenuItem> = tabs
        .iter()
        .filter(|tab| tab.active || Some(*tab) == now.as_ref())
        .map(|tab| {
            let item = MenuItem::new(format!("{}{suffix}", tab.name)).key(format!("pen/{}", tab.key)).lead(ui::icon(&icons::FENCE, 13.0, color(tab.color)));
            item.checked(!among && Some(tab) == now.as_ref()).on_select_tx(puts(Some(tab.name.clone())))
        })
        .collect();
    let new = targets.clone();
    let make = MenuItem::new(format!("New pen…{suffix}")).key("pen-new");
    all.push(make.on_select_tx(move |s: &mut State, tx: &mut Tx| dialogs::open(s, Ask::NewPen(new.clone()), tx)));
    let penned = if among { targets.iter().any(|t| s.task(t).is_some_and(|t| t.pen_id.is_some())) } else { now.is_some() };
    if penned {
        let of = now.filter(|_| !among).map_or_else(|| "their pens".to_owned(), |tab| tab.name);
        all.push(MenuItem::new(format!("Out of {of}{suffix}")).key("pen-out").on_select_tx(puts(None)));
    }
    all
}

/// The tabs over a profile's board.
pub fn bar(s: &State, seen: &Seen) -> Option<El> {
    let Some(Scope::Profile(_)) = s.scope() else { return None };
    home(s)?;
    let live = live(s);
    let of = |tab: &Tab| live.iter().filter(|t| tab.has(t)).count();
    let on = |shows: &Shows| seen.shows == *shows;
    let small = |n: usize| text(n.to_string()).font(type_::FAINT).color(theme::faint());
    let shape = |key: String, label: &str, on: bool, title: &str| {
        let ink = if on { theme::fg() } else { theme::muted() };
        let line = el().h(2.0).fill(if on { theme::accent() } else { Color::TRANSPARENT }).pin(Some(0.0), None, Some(0.0), Some(0.0));
        (ui::tap(key, label).role("tab").a11y_selected(on).h(32.0).px(10.0).gap(6.0).hover(theme::hover()).help(title), ink, line)
    };
    let view = |key: &'static str, label: &str, glyph: &'static Icon, active: bool| {
        let lanes: Vec<_> = seen.tabs.iter().enumerate().filter(|(_, t)| t.active == active).map(|(i, _)| i).collect();
        let tasks = lanes.iter().map(|i| of(&seen.tabs[*i])).sum();
        let title = format!("Every task in an {} pen, in a row for each pen", label.to_lowercase());
        let (shape, ink, line) = shape(
            format!("pens/{label}"),
            label,
            on(&Shows::Lanes(lanes)) && s.profile().is_some_and(|p| s.prefs.pen.get(p).is_some_and(|k| k == key)),
            &title,
        );
        let shape = shape.child(ui::icon(glyph, 12.0, ink)).child(text(label.to_owned()).font(type_::SMALL).color(ink)).child(small(tasks));
        shape.child(line).on_press(move |s: &mut State| pick(s, key))
    };
    let all = {
        let (shape, ink, line) = shape("pens/all".into(), "All", on(&Shows::All), "Every task: drop one here to take it out of its pen");
        let shape = shape.child(text("All").font(type_::SMALL).color(ink)).child(small(live.len())).child(line);
        drops(shape.on_press(|s: &mut State| pick(s, "")), None)
    };
    let views = (!seen.tabs.is_empty()).then(|| {
        row()
            .key("views")
            .items_center()
            .child(view(ACTIVE, "Active", &icons::CIRCLE_PLAY, true))
            .child(view(INACTIVE, "Inactive", &icons::CIRCLE_PAUSE, false))
            .child(el().w(1.0).h(16.0).mx(4.0).fill(theme::line()))
    });
    let one = |(i, tab): (usize, &Tab)| {
        let picked = on(&Shows::Pen(i));
        if !tab.active && !picked {
            return None;
        }
        let title = format!("The {} pen: drop a task here to put it in it; right-click (or click it again) for more", tab.name);
        let (shape, ink, line) = shape(format!("pens/tab/{}-trigger", tab.key), &tab.name, picked, &title);
        let mark = if thread_runs(s, tab) {
            ui::dot(6.0, theme::status(huntaway_client::model::Status::InProgress))
        } else {
            ui::icon(&icons::FENCE, 12.0, color(tab.color))
        };
        let shape = shape.child(mark).child(text(tab.name.clone()).font(type_::SMALL).color(ink).max_w(220.0).truncate()).child(small(of(tab))).child(line);
        let (key, menu) = (tab.key.clone(), tab.key.clone());
        let shape = shape
            .on_press(move |s: &mut State| if picked { s.over = Some(Over::PenMenu(key.clone(), None)) } else { pick(s, &key) })
            .on_secondary_press(move |s: &mut State, p: PointerPress, _: &mut Tx| s.over = Some(Over::PenMenu(menu.clone(), Some((p.x, p.y)))));
        Some(drops(shape, Some(tab.name.clone())))
    };
    let tabs: Vec<El> = seen.tabs.iter().enumerate().filter_map(one).collect();
    let new = ui::icon_button("pens/new", "New pen", &icons::PLUS, 24.0).on_press(|s: &mut State, tx: &mut Tx| dialogs::open(s, Ask::NewPen(Vec::new()), tx));
    let inactive = seen.tabs.iter().filter(|t| !t.active).count();
    let ghost = |key: &str, label: String, glyph: &'static Icon, title: &str| {
        ui::button(key, &label, ui::Kind::Ghost, ui::Look { icon: Some(glyph), ..ui::Look::default() }).help(title.to_owned())
    };
    let rest = (inactive > 0).then(|| {
        ghost("pens/inactive", format!("{inactive} inactive"), &icons::CIRCLE_PAUSE, "The inactive pens: pick one to mark it active")
            .on_press(crate::controls::opens(Over::Pens))
    });
    let own = match seen.shows {
        Shows::Pen(i) => seen.tabs.get(i).cloned(),
        _ => None,
    };
    let own = own.map(|tab| {
        let title = format!("The {} pen's own thread: ask how its tasks are going, add tasks to it, or have it start and chase them", tab.name);
        ghost("pens/own-thread", format!("{} thread", tab.name), &icons::MESSAGE_SQUARE, &title)
            .max_w(220.0)
            .on_press(move |s: &mut State| open_pen_thread(s, &tab))
    });
    let thread = home(s).filter(|(host, _)| s.host(host).is_some_and(can_run_agents)).map(|(host, profile)| {
        let title = "The pens thread: tell its agent what you're working on, and it sets up the pens for it";
        ghost("pens/thread", "Pens thread".into(), &icons::MESSAGES_SQUARE, title)
            .on_press(move |s: &mut State| open_thread(s, &host, "pens.thread", json!({ "profile_id": profile })))
    });
    let left = row()
        .w(0.0)
        .grow(1.0)
        .items_end()
        .scroll_x()
        .scroll_x_wheel(true)
        .child(all)
        .children(views)
        .children(tabs)
        .child(el().pb(4.0).child(new))
        .child(spacer());
    let right = row().items_center().gap(4.0).pb(3.0).children(rest).children(own).children(thread);
    Some(row().key("pens").role("tablist").label("Pens").w_full().h(36.0).items_end().px(12.0).child(left).child(right))
}

/// The agent of the pen's own thread works.
fn thread_runs(s: &State, tab: &Tab) -> bool {
    tab.pens.iter().any(|p| p.thread_id.as_ref().is_some_and(|id| s.board.tasks.get(&(p.host_id.clone(), id.clone())).is_some_and(|t| t.running)))
}

/// Takes the cards that are dropped on `e` into the pen called `name`, or out of theirs.
fn drops(e: El, name: Option<String>) -> El {
    let at = name.as_ref().map_or_else(String::new, |n| pens::key(n));
    e.accepts_payload(|_: &State, p| p.is::<TaskRef>())
        .on_payload_hover(move |s: &mut State, h: &PayloadHover, _: &mut Tx| {
            s.kanban.over_pen = (h.phase() != PayloadHoverPhase::Leave).then(|| at.clone());
        })
        .on_payload_drop_as(move |s: &mut State, t: &TaskRef, _, _: &mut Tx| {
            s.kanban.over_pen = None;
            put(s, std::slice::from_ref(t), name.as_deref());
        })
}

/// What a line of a menu does.
type Act = Box<dyn Fn(&mut State, &mut Tx)>;

pub fn tab_menu(s: &State, key: &str, place: Option<(f32, f32)>, layer: &mut Vec<El>) {
    let tabs = s.profile().map_or_else(Vec::new, |p| pens::tabs(&s.board, p));
    let Some((at, tab)) = tabs.iter().enumerate().find(|(_, t)| t.key == key) else { return };
    let closing = |f: Act| {
        move |s: &mut State, tx: &mut Tx| {
            s.close_over(tx);
            f(s, tx);
        }
    };
    let of = |ask: Ask| move |s: &mut State, tx: &mut Tx| dialogs::open(s, ask.clone(), tx);
    let colors = COLORS.iter().enumerate().map(|(i, (name, _))| {
        let (tab_, label) = (tab.clone(), format!("{}{}", name[..1].to_uppercase(), &name[1..]));
        let set = json!({ "color": name });
        MenuItem::new(label)
            .key(format!("color/{name}"))
            .lead(ui::dot(12.0, color(i)))
            .checked(tab.color == i)
            .on_select_tx(closing(Box::new(move |s, _| change(s, &tab_, &set))))
    });
    let (opens, toggles) = (tab.clone(), tab.clone());
    let mut menu = Menu::new(format!("pens/tab/{key}"))
        .label(tab.name.clone())
        .open(true)
        .min_width(190.0)
        .on_close_tx(|s: &mut State, _: &mut Tx| {
            if matches!(s.over, Some(Over::PenMenu(..))) {
                s.over = None;
                s.kanban.sub = None;
            }
        })
        .focus_return(format!("pens/tab/{key}-trigger"))
        .group_label(tab.name.clone())
        .item(
            menu_icon(MenuItem::new("Open its thread").key("thread"), &icons::MESSAGE_SQUARE)
                .on_select_tx(closing(Box::new(move |s, _| open_pen_thread(s, &opens)))),
        )
        .separator()
        .item(menu_icon(MenuItem::new("Rename…").key("rename"), &icons::PENCIL).on_select_tx(of(Ask::PenName(key.to_owned()))))
        .item(crate::board::sub_menu(s, "Colour", "color", None, colors.collect()))
        .item(MenuItem::new(if tab.active { "Mark inactive" } else { "Mark active" }).key("active").on_select_tx(closing(Box::new(move |s, _| {
            if toggles.active && is_picked(s, &toggles.key) {
                pick(s, "");
            }
            change(s, &toggles, &json!({ "active": !toggles.active }));
        }))))
        .separator();
    for (label, by, there) in [("Move left", -1, at > 0), ("Move right", 1, at + 1 < tabs.len())] {
        if there {
            let key = key.to_owned();
            menu = menu.item(MenuItem::new(label).key(label).on_select_tx(closing(Box::new(move |s, _| step(s, &key, by)))));
        }
    }
    if let Some((x, y)) = place {
        menu = menu.at(x, y);
    }
    menu.separator()
        .item(menu_icon(MenuItem::new("Delete…").key("delete").danger(true), &icons::TRASH_2).on_select_tx(of(Ask::DeletePen(key.to_owned()))))
        .build_overlay(&ui::kit(), layer);
}

/// The pens that aren't active: picking one marks it so.
pub fn inactive_menu(s: &State) -> El {
    let tabs = s.profile().map_or_else(Vec::new, |p| pens::tabs(&s.board, p));
    let live = live(s);
    let line = |tab: &Tab| {
        let of = live.iter().filter(|t| tab.has(t)).count();
        let to = tab.clone();
        ui::tap(format!("pens/activate/{}", tab.key), format!("Mark {} active", tab.name))
            .w_full()
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .radius(6.0)
            .hover(theme::hover())
            .child(ui::icon(&icons::CIRCLE_PLAY, 13.0, theme::muted()))
            .child(text(tab.name.clone()).font(type_::NAV).color(theme::fg()).w(0.0).grow(1.0).truncate())
            .child(text(of.to_string()).font(type_::FAINT).color(theme::faint()))
            .on_press(move |s: &mut State| {
                s.over = None;
                change(s, &to, &json!({ "active": true }));
                pick(s, &to.key);
            })
    };
    ui::popover("pens/inactive-list", "pens/inactive", Side::Bottom, Align::End, 230.0)
        .role("dialog")
        .label("Mark a pen active")
        .modal_tx(true, State::close_over)
        .child(ui::group("Mark a pen active"))
        .children(tabs.iter().filter(|t| !t.active).map(line))
}

/// Folds the lane of a pen, or opens it again.
pub fn fold(s: &mut State, key: &str) {
    let Some(at) = s.profile().map(|p| format!("{p}/{key}")) else { return };
    s.prefer(|p| {
        if !p.folded.remove(&at) {
            p.folded.insert(at);
        }
    });
}

pub fn is_folded(s: &State, key: &str) -> bool {
    s.profile().is_some_and(|p| s.prefs.folded.contains(&format!("{p}/{key}")))
}

/// What the lanes say when there is no pen to have one.
pub fn no_lanes(s: &State) -> &'static str {
    if s.profile().is_some_and(|p| is_picked(s, ACTIVE) && s.prefs.pen.contains_key(p)) {
        "No pen is active: pick one from the inactive pens to mark it active"
    } else {
        "No pen is inactive: a pen's tab's menu marks it inactive"
    }
}
