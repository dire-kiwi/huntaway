//! An open task (apps/web/src/components/task/TaskView.tsx): its header, its tabs and what matters of it beside them.

use std::collections::HashMap;
use std::sync::Arc;

use huntaway_client::logic::board::background_idle;
use huntaway_client::logic::details::{Facts, opening_tab};
use huntaway_client::logic::kanban::can_run_agents;
use huntaway_client::logic::query::dependency_queued;
use huntaway_client::logic::time::is_due;
use huntaway_client::model::{Status, Task};
use rune::tok::TextStyle;
use rune::{Color, Cx, El, TextEdit, Tx, col, el, row, spacer, text};
use rune_kit::Menu;
use serde_json::{Value, json};

use crate::action::{self, Action};
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{composer, details, dialogs, icons, thread};

/// How wide a task is shown at most, and from which width on it has the column of what matters.
const WIDE: f32 = 1400.0;
const WITH_ITEMS: f32 = 880.0;
const ITEMS: f32 = 320.0;
/// From which width on its tabs and buttons are in one line with its title.
const ONE_LINE: f32 = 1060.0;
const EDGE: f32 = 32.0;

/// A part of a task's view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Thread,
    Details,
}

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Self::Thread => "Thread",
            Self::Details => "Details",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Thread => "task/tab/thread",
            Self::Details => "task/tab/details",
        }
    }
}

/// Where the title is being written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Renames {
    Header,
    Details,
}

#[derive(Default)]
pub struct Ui {
    pub seen: Option<Seen>,
    /// Why the open task wasn't changed the last time.
    pub refused: Option<String>,
    /// What is under way for each task, by a name.
    acts: HashMap<(TaskRef, &'static str), Action>,
    /// The tab that was picked for the open task; the one it opens on without it.
    pub tab: Option<Tab>,
    pub renames: Option<Renames>,
    pub title: TextEdit,
    /// The description as it was when it began to be changed.
    pub describing: Option<String>,
    pub description: TextEdit,
    pub fields: [details::Draft; 3],
    /// Which of the tasks that went to a closed one takes its place.
    pub heir: Option<String>,
    /// The commit whose failed checks the agent was sent.
    pub sent_checks: Option<String>,
}

impl Ui {
    pub fn of(&self, t: &TaskRef, name: &'static str) -> Option<&Action> {
        self.acts.get(&(t.clone(), name))
    }

    /// Another task is open: nothing that was written of the last one is kept.
    pub fn left(&mut self) {
        *self = Self { seen: self.seen.take(), acts: std::mem::take(&mut self.acts), ..Self::default() };
    }
}

/// Calls `method` for `t`, as what is under way there by `name`.
pub fn act(s: &mut State, t: &TaskRef, name: &'static str, method: &'static str, payload: Value, then: impl FnOnce(&mut State, Option<Value>) + 'static) {
    let at = (t.clone(), name);
    action::run(s, &t.host, method, payload, move |s| s.task.acts.entry(at.clone()).or_default(), move |s, answer, _| then(s, answer));
}

/// The open task, once its host was told that its review is read.
pub struct Seen {
    pub task: TaskRef,
    /// The host hasn't answered yet.
    pub telling: bool,
}

/// The task over the board.
pub fn dialog(s: &State, t: &TaskRef, (width, height): (f32, f32), cx: &mut Cx<State>) -> El {
    let (w, h) = ((width - 2.0 * EDGE).min(WIDE), height - 2.0 * EDGE);
    let card = panel(s, t, w - 2.0, cx)
        .key("task/dialog")
        .role("dialog")
        .label("Task")
        .size(w, h)
        .radius(12.0)
        .clip_rounded(12.0)
        .border(1.0, theme::line_strong())
        .border_layout()
        .shadow(20.0, 60.0, rune::Color::BLACK.alpha(0.5));
    // One at a time: of two that are open, Rune may take the lower for the top one and keep every press from the other.
    let card = if s.over.is_some() || s.popup.is_some() { card } else { card.modal_tx(true, State::close_task) };
    ui::over("task/over").center().child(card)
}

fn tabs() -> Vec<Tab> {
    vec![Tab::Thread, Tab::Details]
}

/// The tab that is shown of `task`.
pub fn shown(s: &State, task: &Task) -> Tab {
    s.task.tab.unwrap_or_else(|| if opening_tab(task) == "details" { Tab::Details } else { Tab::Thread })
}

/// The task in `width` points.
pub fn panel(s: &State, t: &TaskRef, width: f32, cx: &mut Cx<State>) -> El {
    let shell = col().h_full().fill(theme::bg());
    let Some(task) = s.task(t).cloned() else {
        let said = if s.board.loaded { ui::prose("This task isn't on the board any more.").w(280.0) } else { ui::spinner(22.0, theme::accent()) };
        let close = ui::icon_button("task/close", "Close (Esc)", &icons::X, 28.0).on_press(State::close_task);
        return shell.child(row().w_full().padding(10.0).justify_end().child(close)).child(col().w_full().grow(1.0).center().child(said));
    };
    let tab = shown(s, &task);
    let column = width >= WITH_ITEMS;
    let room = if column { width - ITEMS - 1.0 } else { width };
    let body = match tab {
        Tab::Thread => thread::view(s, t, &task, room, cx),
        Tab::Details => col().key("details").w(room).grow(1.0).min_h(0.0).child(details::tab(s, t, &task, room, column)),
    };
    let held = (tab == Tab::Thread).then(|| details::held_bar(s, t, &task, room)).flatten();
    let talk = col().key("talk").w(room).h_full().children(held).child(body).child(composer::view(s, t, &task));
    let aside = column.then(|| {
        let beside = if tab == Tab::Details { details::side(s, t, &task, ITEMS) } else { details::key_items(s, t, &task, ITEMS) };
        row().key("aside").h_full().child(el().w(1.0).h_full().fill(theme::line())).child(beside)
    });
    let refused = s.task.refused.as_ref().map(|why| ui::error_bar("task/refused", why, |s| s.task.refused = None));
    let head = shell.children(header(s, t, &task, tab, width)).child(ui::line().key("task/line")).children(refused);
    head.child(row().key("task/body").w_full().grow(1.0).min_h(0.0).child(talk).children(aside))
}

/// The tabs, the shown one on a ground of its own.
fn strip(tab: Tab) -> El {
    let one = |t: Tab| {
        let on = t == tab;
        ui::tap(t.key(), t.name())
            .role("tab")
            .a11y_selected(on)
            .h(24.0)
            .px(9.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .child(text(t.name()).font(type_::SMALL).color(if on { theme::fg() } else { theme::muted() }))
            .on_press(move |s: &mut State| s.task.tab = Some(t))
    };
    row().key("task/tabs").role("tablist").label("Task").items_center().gap(2.0).children(tabs().into_iter().map(one))
}

/// Where the task is: its project, its group or its profile.
fn place(s: &State, task: &Task) -> Option<String> {
    if let Some(p) = s.project_of(task) {
        return Some(p.name.clone());
    }
    let profile = s.board.profiles.iter().find(|p| p.host_id == task.host_id && p.id == task.profile_id);
    task.group_name.clone().filter(|_| Facts::of(task).group).or_else(|| profile.map(|p| p.name.clone()))
}

fn header(s: &State, t: &TaskRef, task: &Arc<Task>, tab: Tab, width: f32) -> Vec<El> {
    let place = place(s, task).map(|name| {
        row().key("project").items_center().gap(8.0).child(text(name).font(type_::NAV).color(theme::muted()).max_w(180.0).truncate()).child(ui::icon(
            &icons::CHEVRON_RIGHT,
            13.0,
            theme::faint(),
        ))
    });
    let (who, starred) = (t.clone(), task.starred);
    let star = ui::tap("task/star", if starred { "Remove star" } else { "Star" })
        .a11y_selected(starred)
        .center()
        .size(28.0, 28.0)
        .radius(6.0)
        .hover(theme::hover())
        .help(if starred { "Remove star" } else { "Star" })
        .child(if starred { ui::icon(&icons::STAR_ON, 14.0, theme::amber()) } else { ui::icon(&icons::STAR, 14.0, theme::faint()) })
        .on_press(move |s: &mut State| s.update_task(&who, json!({ "starred": !starred })));
    let scratch = Facts::of(task).scratch.then(|| ui::tag("scratch", theme::accent(), theme::accent().alpha(0.1)).key("scratch"));
    let title = if s.task.renames == Some(Renames::Header) {
        details::title_field(s, t).key("task/title").w(0.0).grow(1.0).min_h(28.0).h(28.0).py(4.0)
    } else {
        text(task.title.clone())
            .key("task/name")
            .role("heading")
            .font(TextStyle::new(13.5, 500.0))
            .color(theme::fg())
            .shrink()
            .truncate()
            .help(format!("{}\nDouble-click to rename", task.title))
            .on_double_press(|s: &mut State, tx: &mut Tx| details::rename(s, Renames::Header, tx))
    };
    let who = t.clone();
    let pin = (task.title_pinned && s.task.renames != Some(Renames::Header)).then(|| {
        ui::icon_button("task/unpin", "Unpin title", &icons::PIN, 24.0)
            .help("Renamed by hand, so it keeps this title. Click to let the title follow your messages again.")
            .on_press(move |s: &mut State| s.update_task(&who, json!({ "title_pinned": false })))
    });
    let (size, glyph) = if s.beside { ("Expand over the board", &icons::MAXIMIZE_2) } else { ("Show beside the board", &icons::MINIMIZE_2) };
    let one_line = width >= ONE_LINE;
    let more = if one_line { controls(s, t, task, tab) } else { Vec::new() };
    let top = row()
        .key("task/header")
        .w_full()
        .h(48.0)
        .items_center()
        .gap(8.0)
        .pl(16.0)
        .pr(12.0)
        .children(place)
        .child(ui::icon(icons::agent(s.agent_of(task)), 13.0, theme::muted()))
        .child(text(task.key.clone()).font(TextStyle::new(12.0, 400.0).mono()).color(theme::faint()).selectable(true))
        .children(scratch)
        .child(title)
        .children(pin)
        .child(star)
        .child(spacer().key("space"))
        .children(more)
        .child(ui::icon_button("task/size", size, glyph, 28.0).on_press(|s: &mut State| s.beside = !s.beside))
        .child(ui::icon_button("task/close", "Close (Esc)", &icons::X, 28.0).on_press(State::close_task));
    let under = (!one_line).then(|| {
        let all = controls(s, t, task, tab);
        row().key("task/controls").w_full().h(38.0).items_center().gap(6.0).px(12.0).border_sides([1.0, 0.0, 0.0, 0.0], theme::line()).children(all)
    });
    let failed = ["agent", "title"].into_iter().filter_map(|name| s.task.of(t, name).and_then(|a| a.error.as_ref()).map(|why| (name, why)));
    // The Details say it of the title that is written there.
    let failed = failed.filter(|(name, _)| *name != "title" || s.task.renames == Some(Renames::Header)).map(|(name, why)| {
        let (who, lead) = (t.clone(), if name == "agent" { "" } else { "Couldn't rename the task: " });
        ui::error_bar(&format!("task/error/{name}"), &format!("{lead}{why}"), move |s| {
            s.task.acts.remove(&(who.clone(), name));
        })
    });
    [Some(top), under].into_iter().flatten().chain(failed).collect()
}

/// What can be done with the task, and its tabs.
fn controls(s: &State, t: &TaskRef, task: &Arc<Task>, tab: Tab) -> Vec<El> {
    let facts = Facts::of(task);
    let small = |key: &str, title: &str, glyph, help: &str| {
        ui::button(key, title, Kind::Ghost, Look { icon: Some(glyph), ..Look::default() }).h(26.0).px(8.0).help(help.to_owned())
    };
    let settles = (task.kind == "task" && !facts.lasting && task.task_type.as_deref() != Some("routine") && task.parent_id.is_none()).then(|| {
        let (on, who) = (task.settled_at.is_some(), t.clone());
        let help = if on {
            "Settled in the thread inbox (its column is unchanged). Click to move it back to the inbox"
        } else {
            "Settle the thread out of the inbox without changing its column"
        };
        small("task/settle", if on { "Unsettle" } else { "Settle" }, if on { &icons::ROTATE_CCW } else { &icons::CHECK }, help)
            .a11y_selected(on)
            .on_press(move |s: &mut State| s.update_task(&who, json!({ "settled": !on })))
    });
    let who = t.clone();
    let bell = match &task.remind_at {
        Some(at) => {
            let due = is_due(Some(at), s.now);
            let what = task.reminder.as_ref().filter(|r| !r.is_empty()).map_or_else(String::new, |r| format!(" · {r}"));
            let help = format!("Reminder: {}{what}", s.zone.date_time(at));
            small(REMIND, &s.zone.reminder(at, s.now), if due { &icons::BELL_RING } else { &icons::BELL }, &help)
        }
        None => ui::icon_button(REMIND, "Remind me", &icons::BELL, 28.0),
    };
    let bell = bell.on_press(move |s: &mut State| s.over = Some(Over::TaskReminder(who.clone())));
    settles.into_iter().chain([bell, strip(tab)]).chain(run_button(s, t, task)).collect()
}

const REMIND: &str = "task/remind-trigger";

/// When to be reminded of the open task.
pub fn remind_menu(s: &State, t: &TaskRef, layer: &mut Vec<El>) {
    let menu = Menu::new("task/remind").open(true).label("Remind me").on_close_tx(State::close_over).focus_return(REMIND);
    dialogs::remind_items(s, t).into_iter().fold(menu, Menu::item).build_overlay(&ui::kit(), layer);
}

/// Starts the agent, or stops all that goes on for the task.
fn run_button(s: &State, t: &TaskRef, task: &Arc<Task>) -> Option<El> {
    let facts = Facts::of(task);
    let busy = s.task.of(t, "agent").is_some_and(Action::busy);
    let acts = |key: &str, title: &str, kind, glyph, method: &'static str, payload: Value| {
        let t = t.clone();
        ui::button(key, title, kind, Look { icon: Some(glyph), busy, disabled: false }).h(26.0).on_press(move |s: &mut State| {
            if method == "tasks.send" {
                s.task.tab = Some(Tab::Thread);
            }
            act(s, &t, "agent", method, payload.clone(), |_, _| {});
        })
    };
    let reviewing = task.review.as_ref().is_some_and(|r| r.state == "running") || task.summaries.iter().any(|s| s.state == "running");
    if task.running || reviewing {
        let idle = background_idle(task);
        let help = match (idle, task.running) {
            (true, _) => "Stop the agent's run, and the background work it left going with it. The agent is told what stopped with your next message.",
            (_, true) => "Stop the agent. It keeps what it has done, and carries on with your next message.",
            _ => "Stop the review and the summaries",
        };
        let stop = acts("task/stop", if idle { "Stop all" } else { "Stop" }, Kind::Secondary, &icons::SQUARE, "tasks.stop", json!({ "id": t.id }));
        return Some(stop.help(help));
    }
    if dependency_queued(task) {
        let words = text("Queued").font(type_::BUTTON).color(theme::muted());
        let mark = ui::icon(&icons::CLOCK, 12.0, theme::muted());
        let help = "Its agent starts once the tasks it depends on are merged";
        return Some(row().key("task/queued").items_center().gap(5.0).px(8.0).help(help).child(mark).child(words));
    }
    let can = s.host(&t.host).is_some_and(can_run_agents) && task.session_id.is_none() && task.status != Status::Done;
    (can && !facts.lasting && task.task_type.as_deref() != Some("routine"))
        .then(|| acts("task/start", "Start", Kind::Primary, &icons::PLAY, "tasks.send", json!({ "id": t.id, "text": "" })))
}
