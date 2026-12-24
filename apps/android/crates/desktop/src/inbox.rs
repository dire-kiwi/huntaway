//! The threads workspace: a profile's threads as an inbox in the sidebar, the open one beside it
//! (apps/web/src/components/layout/sidebar/{ThreadSidebar,ThreadInboxItem}.tsx, layout/ThreadWorkspace.tsx).

use std::sync::Arc;

use huntaway_client::logic::badges::{Mark, badges};
use huntaway_client::logic::board::{profile_names, unread_in_review};
use huntaway_client::logic::details::Facts;
use huntaway_client::logic::inbox::{Inbox, Only, Sort, threads};
use huntaway_client::logic::kanban::Scope;
use huntaway_client::logic::sidebar::{host_has, profile_of};
use huntaway_client::logic::time::is_due;
use huntaway_client::model::{Project, Status, Task};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, PointerPress, TextEdit, Tx, col, row, spacer, text};
use rune_kit::{Menu, MenuItem};
use serde_json::json;

use crate::badges::{artifacts, badge, state};
use crate::board::{move_items, reason, said_when, sub_menu, wait_said};
use crate::dialogs::{self, Ask, menu_icon};
use crate::page::{PROJECT_ASSISTANTS, Page};
use crate::sidebar::{self, WIDTH, avatar};
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons, new_task, projects};

/// How many settled threads are listed at a time.
const PAGE: usize = 25;
const SCRATCH: &str = "scratch";

#[derive(Default)]
pub struct Ui {
    pub search: TextEdit,
    /// How many times more of the settled ones were asked for.
    pages: usize,
    /// The profile that they were searched in.
    of: Option<String>,
}

fn projects_of<'a>(s: &'a State, name: &str) -> Vec<&'a Project> {
    s.board.projects.iter().filter(|p| profile_of(&s.board, &p.host_id, &p.profile_id) == Some(name)).collect()
}

/// What the profile's inbox is narrowed to, while that is there.
fn only<'a>(s: &'a State, name: &str) -> Option<&'a Only> {
    s.prefs.inbox_only.get(name).filter(|of| match of {
        Only::Project(host, id) => s.project(host, id).is_some_and(|p| profile_of(&s.board, host, &p.profile_id) == Some(name)),
        Only::Scratch => true,
    })
}

fn inbox(s: &State, name: &str, only: Option<&Only>, search: &str) -> Inbox {
    let project = |t: &Task| s.project_of(t).map(|p| p.name.as_str());
    Inbox::new(&threads(&s.board, name), s.prefs.inbox_sort, only, search, s.now, project)
}

/// All the threads of a profile.
pub fn all(s: &State, name: &str) -> Inbox {
    inbox(s, name, None, "")
}

/// Opens the first thread that waits, when none is open.
pub fn follow(s: &mut State) -> bool {
    if !s.prefs.threads || s.over.is_some() || !s.top.is_empty() {
        return false;
    }
    let first = s.profile().and_then(|name| inbox(s, name, only(s, name), "").active().next().map(|t| TaskRef::of(t)));
    let opens = first.is_some();
    if let Some(t) = first {
        s.open_task(t);
    }
    opens
}

/// Goes on from `t`, which leaves the inbox: to the thread after it, or out of it where it isn't one of the inbox.
pub fn leave(s: &mut State, t: &TaskRef) {
    if s.open.as_ref() != Some(t) {
        return;
    }
    let next = s.profile().filter(|_| s.prefs.threads && s.page == Page::Board).and_then(|name| {
        let all = inbox(s, name, only(s, name), "");
        let gone = Task { host_id: t.host.clone(), id: t.id.clone(), ..Task::default() };
        all.after(&gone).map(|next| TaskRef::of(next)).filter(|next| next != t)
    });
    s.shut_task();
    if let Some(next) = next {
        s.open_task(next);
    }
}

/// Settles a thread out of the inbox, or takes it back.
pub fn settle(s: &mut State, t: &TaskRef, on: bool) {
    if on && s.prefs.threads {
        leave(s, t);
    }
    s.update_task(t, json!({ "settled": on }));
}

pub fn view(s: &State) -> El {
    let names = profile_names(&s.board.profiles);
    let shown = s.profile();
    let whole = shown.map(|name| all(s, name)).unwrap_or_default();
    let new = ui::button("inbox/new", "New", Kind::Primary, Look { icon: Some(&icons::PLUS), ..Look::default() }).h(26.0).help("Start a new thread (c)");
    let new = new.on_press(|s: &mut State, tx: &mut Tx| new_task::open(s, Status::Todo, tx));
    let tabs = (names.len() > 1).then(|| {
        let one = |name: &&str| {
            let (on, to) = (Some(*name) == shown, (*name).to_owned());
            let of = all(s, name);
            let (count, attention) = (of.active().count(), of.attention());
            let (ink, hot) = (if on { theme::fg() } else { theme::muted() }, theme::status(Status::NeedsAttention));
            let help = if on { format!("{name}'s threads ({count} in inbox)") } else { format!("Switch to {name}'s threads ({count} in inbox)") };
            let said = (count > 0).then(|| {
                let help = if attention > 0 { format!("{attention} need attention") } else { format!("{count} in inbox") };
                text(count.to_string()).font(TextStyle::new(10.5, 600.0)).color(if attention > 0 { hot } else { theme::faint() }).help(help)
            });
            ui::tap(format!("inbox/profile/{name}"), (*name).to_owned())
                .role("tab")
                .a11y_selected(on)
                .h(26.0)
                .px(6.0)
                .gap(6.0)
                .radius(6.0)
                .fill(if on { theme::raised() } else { Color::TRANSPARENT })
                .hover(theme::hover())
                .help(help)
                .child(avatar(name, on))
                .child(text((*name).to_owned()).font(type_::SMALL).color(ink).max_w(90.0).truncate())
                .children(said)
                .on_press(move |s: &mut State| s.switch(&to))
        };
        row().key("inbox/profiles").role("tablist").label("Profiles").w_full().flex_wrap().gap(2.0).px(8.0).pb(4.0).children(names.iter().map(one))
    });
    let assistant = shown.and_then(|name| sidebar::assistant_line(s, name)).map(|line| col().key("assistant/line").w_full().px(8.0).pb(4.0).child(line));
    let body = shown.map(|name| col().key(format!("inbox/of/{name}")).w_full().grow(1.0).min_h(0.0).children(threads_view(s, name, &whole)));
    col()
        .key("sidebar")
        .role("navigation")
        .label("Thread inbox")
        .w(WIDTH)
        .h_full()
        .fill(theme::panel())
        .child(sidebar::head(s, shown.map(|_| new)))
        .child(sidebar::modes(s, &whole))
        .children(tabs)
        .children(assistant)
        .children(body)
        .children(sidebar::trouble_view(s))
        .child(ui::line())
        .child(sidebar::foot(s))
}

/// What narrows the inbox, and its threads by what they wait for.
fn threads_view(s: &State, name: &str, whole: &Inbox) -> Vec<El> {
    let search = if s.inbox.of.as_deref() == Some(name) { s.inbox.search.text.trim() } else { "" };
    let only = only(s, name);
    let of = inbox(s, name, only, search);
    let owner = name.to_owned();
    let field = ui::input("inbox/search", "Search threads", "Search threads…", &s.inbox.search)
        .single_line()
        .min_h(28.0)
        .on_edit(|s: &mut State| &mut s.inbox.search)
        .on_input_change(move |s: &mut State, _: &mut Tx| (s.inbox.of, s.inbox.pages) = (Some(owner.clone()), 0));
    let count = |p: Option<&Project>| whole.active().filter(|t| s.project_of(t).map(|p| (&p.host_id, &p.id)) == p.map(|p| (&p.host_id, &p.id))).count();
    let mut lines = vec![(String::new(), format!("All projects ({})", whole.active().count()))];
    lines.extend(projects_of(s, name).iter().map(|p| (format!("{}/{}", p.host_id, p.id), format!("{} · {} ({})", p.key, p.name, count(Some(p))))));
    let loose = whole.active().filter(|t| t.project_id.is_none()).count();
    if loose > 0 || only == Some(&Only::Scratch) {
        lines.push((SCRATCH.into(), format!("Scratch / no project ({loose})")));
    }
    let now = match only {
        None => String::new(),
        Some(Only::Scratch) => SCRATCH.into(),
        Some(Only::Project(host, id)) => format!("{host}/{id}"),
    };
    let owner = name.to_owned();
    let select = form::select("inbox/only", "Filter by project", lines, &now, move |s, id| {
        let of = match id {
            "" => None,
            SCRATCH => Some(Only::Scratch),
            _ => id.split_once('/').map(|(host, id)| Only::Project(host.to_owned(), id.to_owned())),
        };
        projects::only(s, &owner, of);
    });
    let picked = if let Some(Only::Project(host, id)) = only { s.project(host, id) } else { None };
    let helper = picked.filter(|p| s.host(&p.host_id).is_some_and(|h| host_has(h, PROJECT_ASSISTANTS))).map(|p| {
        let page = Page::ProjectAssistant { host: p.host_id.clone(), id: p.id.clone() };
        let help = format!("{}'s assistant: a lasting conversation about this project, its tasks and its open work", p.name);
        ui::icon_button("inbox/assistant", &format!("{}'s assistant", p.name), &icons::BOT, 26.0)
            .help(help)
            .on_press(move |s: &mut State| s.visit(page.clone()))
    });
    let (sort_help, sort_glyph) = match s.prefs.inbox_sort {
        Sort::Priority => ("Sorted by priority (attention & review first). Click for most recent", &icons::ARROW_DOWN_WIDE_NARROW),
        Sort::Recent => ("Sorted by most recent activity. Click for priority", &icons::CLOCK),
    };
    let sort = ui::icon_button("inbox/sort", "Toggle thread sort order", sort_glyph, 26.0).help(sort_help).on_press(|s: &mut State| {
        s.prefer(|p| p.inbox_sort = if p.inbox_sort == Sort::Priority { Sort::Recent } else { Sort::Priority });
    });
    let find = ui::icon_button("projects/search", "Search projects (g or Ctrl+K)", &icons::SEARCH, 26.0);
    let find = find.on_press(|s: &mut State, tx: &mut Tx| projects::search(s, tx));
    let tools = row().w_full().gap(2.0).items_center().child(select.h(28.0).w(0.0).grow(1.0)).children(helper).child(sort).child(find);
    let narrows = col().key("inbox/narrow").w_full().px(8.0).pb(6.0).gap(6.0).child(field).child(tools);
    if !search.is_empty() && of.is_empty() {
        let said = text(format!("No threads match “{search}”")).key("none").font(type_::SMALL).color(theme::faint()).w_full().wrap().px(16.0).py(12.0);
        return vec![narrows, said];
    }
    let searching = !search.is_empty();
    let rows = |of: &[Arc<Task>], small: bool| -> Vec<El> { of.iter().map(|t| thread(s, t, only.is_none(), small)).collect() };
    let settled = || {
        let shown = of.settled.len().min(PAGE * (s.inbox.pages + 1));
        let mut all = rows(&of.settled[..shown], true);
        let left = of.settled.len() - shown;
        if left > 0 {
            let said = format!("Show {} more settled ({left} remaining)", left.min(PAGE));
            let more = ui::tap("inbox/more", said.clone()).w_full().center().h(28.0).radius(6.0).hover(theme::hover());
            all.push(more.child(text(said).font(type_::FAINT).color(theme::muted())).on_press(|s: &mut State| s.inbox.pages += 1));
        }
        all
    };
    let waits = || {
        if of.inbox.is_empty() && of.pinned.is_empty() && !searching {
            return vec![zero(if of.settled.is_empty() { "No active threads yet." } else { "All active threads are settled." })];
        }
        rows(&of.inbox, false)
    };
    let part = |key, label, glyph, count, opens| Part { key, label, glyph, count, opens, searching };
    let some = |tasks: &[Arc<Task>]| !tasks.is_empty();
    let sections = [
        some(&of.pinned).then(|| part("pinned", "Pinned", &icons::STAR, of.pinned.len(), true).view(s, || rows(&of.pinned, false))),
        Some(part("inbox", "Inbox", &icons::INBOX, of.inbox.len(), true).view(s, waits)),
        some(&of.snoozed).then(|| part("snoozed", "Snoozed", &icons::BELL, of.snoozed.len(), false).view(s, || rows(&of.snoozed, false))),
        some(&of.backlog).then(|| part("backlog", "Backlog", &icons::LIST_TODO, of.backlog.len(), false).view(s, || rows(&of.backlog, true))),
        some(&of.settled).then(|| part("settled", "Settled", &icons::ARCHIVE, of.settled.len(), false).view(s, settled)),
    ];
    vec![narrows, ui::scroller("inbox/scroll").grow(1.0).px(6.0).pb(8.0).gap(4.0).children(sections.into_iter().flatten())]
}

/// A part of the inbox that folds.
struct Part {
    key: &'static str,
    label: &'static str,
    glyph: &'static Icon,
    count: usize,
    /// It is open at first.
    opens: bool,
    searching: bool,
}

impl Part {
    fn view(self, s: &State, lines: impl FnOnce() -> Vec<El>) -> El {
        let turned = format!("inbox {}", self.key);
        let open = self.searching || self.opens != s.prefs.turned.contains(&turned);
        let head = ui::tap(format!("inbox/part/{}", self.key), self.label)
            .expanded(open)
            .w_full()
            .h(26.0)
            .px(6.0)
            .gap(5.0)
            .radius(5.0)
            .hover(theme::hover())
            .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint()))
            .child(ui::icon(self.glyph, 11.0, theme::faint()))
            .child(text(self.label).font(type_::HEADING).color(theme::muted()))
            .child(text(self.count.to_string()).font(type_::FAINT).color(theme::faint()))
            .on_press(move |s: &mut State| s.turn(&turned));
        let lines = open.then(lines).unwrap_or_default();
        col().key(format!("part/{}", self.key)).role("group").label(format!("{} threads", self.label)).w_full().gap(2.0).child(head).children(lines)
    }
}

fn zero(why: &str) -> El {
    let said = |what: &str, ink| text(what.to_owned()).font(type_::SMALL).color(ink);
    let mark = ui::icon(&icons::CIRCLE_CHECK, 20.0, theme::faint());
    col().key("zero").w_full().items_center().gap(4.0).py(24.0).child(mark).child(said("Inbox zero", theme::muted())).child(said(why, theme::faint()))
}

/// A thread of the inbox. A small one is only its key and its title.
fn thread(s: &State, t: &Arc<Task>, named: bool, small: bool) -> El {
    let (who, menu) = (TaskRef::of(t), TaskRef::of(t));
    let at = format!("thread/{}/{}", t.host_id, t.id);
    let (open, settled) = (s.open.as_ref() == Some(&who), t.settled_at.is_some());
    let unread = unread_in_review(t).then(|| ui::dot(6.0, theme::status(Status::InReview)).key("unread").role("img").label("New in review"));
    let project =
        s.project_of(t).filter(|_| named).map(|p| text(format!("· {}", p.name)).key("project").font(type_::FAINT).color(theme::faint()).shrink().truncate());
    let star = (t.starred && !settled).then(|| row().key("star").role("img").label("Pinned").child(ui::icon(&icons::STAR_ON, 10.0, theme::amber())));
    let bell = t.remind_at.as_deref().map(|when| {
        let due = is_due(Some(when), s.now);
        let ink = if due { theme::amber() } else { theme::faint() };
        let mark = ui::icon(if due { &icons::BELL_RING } else { &icons::BELL }, 10.0, ink);
        row().key("bell").items_center().gap(3.0).child(mark).child(text(s.zone.reminder(when, s.now)).font(type_::FAINT).color(ink))
    });
    let top = row()
        .w_full()
        .h(18.0)
        .items_center()
        .gap(5.0)
        .child(ui::status_icon(t.status, 12.0))
        .children(unread)
        .child(ui::icon(icons::agent(s.agent_of(t)), 11.0, theme::muted()))
        .child(text(t.key.clone()).font(type_::KEY).color(theme::faint()))
        .children(project)
        .children(star)
        .child(spacer().key("space"))
        .children(bell)
        .child(state(s, t, &said_when(t, s.now), false).key("state"));
    let ink = if open || unread_in_review(t) { theme::fg() } else { theme::muted() };
    let title = text(t.title.clone()).key("title").font(type_::SMALL).color(if settled { theme::faint() } else { ink }).w_full();
    let title = if small { title.truncate() } else { title.max_lines(2) };
    let why = t.attention_reason.as_ref().filter(|_| !small && t.status == Status::NeedsAttention).map(|why| reason(why, 2).key("why"));
    let waits = wait_said(t).filter(|_| !small && t.status != Status::NeedsAttention);
    let waits = waits.map(|said| text(said).key("waits").font(type_::FAINT).color(theme::muted()).w_full().truncate());
    let made = (!small).then(|| marks(s, t, &at)).flatten();
    ui::tap(at.clone(), format!("{} {}", t.key, t.title))
        .a11y_selected(open)
        .w_full()
        .px(8.0)
        .py(6.0)
        .radius(7.0)
        .fill(if open { theme::raised() } else { Color::TRANSPARENT })
        .hover(theme::hover())
        .hover_group()
        .child(col().w(0.0).grow(1.0).gap(2.0).child(top).child(title).children(why).children(waits).children(made))
        .child(actions(t, &at))
        .on_press(move |s: &mut State| s.open_task(who.clone()))
        .on_secondary_press(move |s: &mut State, p: PointerPress, _: &mut Tx| {
            s.kanban.sub = None;
            s.over = Some(Over::MarkedMenu(menu.clone(), [p.x, p.y]));
        })
}

/// What a thread has come to: its review, its todos, its pull request and branch.
fn marks(s: &State, t: &Arc<Task>, at: &str) -> Option<El> {
    let reviewed = |m: Mark| matches!(m, Mark::Reviewing | Mark::Reviewed | Mark::Issues | Mark::ReviewEnded);
    let all = badges(&s.board, &s.relations(), t, s.now, &s.zone);
    let review = all.iter().filter(|b| reviewed(b.mark)).map(|b| badge(at, t, b, false));
    let done = t.todos.iter().filter(|todo| todo.status == "completed").count();
    let todos = (!t.todos.is_empty()).then(|| {
        let said = format!("{done}/{}", t.todos.len());
        let help = format!("{done} of {} todos completed", t.todos.len());
        row()
            .key("todos")
            .items_center()
            .gap(3.0)
            .help(help)
            .child(ui::icon(&icons::CHECK, 10.0, theme::faint()))
            .child(text(said).font(type_::FAINT).color(theme::faint()))
    });
    let copied = s.copied.as_ref().is_some_and(|(of, _)| *of == TaskRef::of(t));
    let made = artifacts(at, t, &crate::badges::Asked::of(s, t), copied);
    let all: Vec<El> = review.chain(todos).chain(made).collect();
    (!all.is_empty()).then(|| row().key("marks").w_full().items_center().gap(8.0).clip_rounded(0.0).children(all))
}

/// What the pointer finds on a thread: to pin it, to put it off, to settle it.
fn actions(t: &Arc<Task>, at: &str) -> El {
    let settled = t.settled_at.is_some();
    let button = |what: &str, label: String, help: &str, glyph, ink| {
        ui::tap(format!("{at}/{what}"), label).center().h(20.0).px(4.0).gap(3.0).radius(4.0).hover(theme::hover()).help(help).child(ui::icon(glyph, 11.0, ink))
    };
    let (who, starred) = (TaskRef::of(t), t.starred);
    let pin = (!settled).then(|| {
        let (help, glyph, ink) = if starred { ("Unpin", &icons::STAR_ON, theme::amber()) } else { ("Pin to top", &icons::STAR, theme::muted()) };
        let label = format!("{} {}", if starred { "Unpin" } else { "Pin" }, t.title);
        button("pin", label, help, glyph, ink).on_press(move |s: &mut State| s.update_task(&who, json!({ "starred": !starred })))
    });
    let who = TaskRef::of(t);
    let bell = (!settled).then(|| {
        button("snooze", format!("Snooze {}", t.title), "Snooze / set reminder", &icons::BELL, theme::muted())
            .on_press(move |s: &mut State, tx: &mut Tx| dialogs::open(s, Ask::Reminder(who.clone()), tx))
    });
    let who = TaskRef::of(t);
    let (verb, word, help, glyph) = if settled {
        ("Unsettle", "Restore", "Move back to inbox", &icons::ROTATE_CCW)
    } else {
        ("Settle", "Settle", "Settle thread (leaves kanban status unchanged)", &icons::CHECK)
    };
    let settles = button("settle", format!("{verb} {}", t.title), help, glyph, theme::muted())
        .child(text(word).font(type_::FAINT).color(theme::muted()))
        .on_press(move |s: &mut State| settle(s, &who, !settled));
    row()
        .key("actions")
        .pin(Some(3.0), Some(4.0), None, None)
        .items_center()
        .radius(5.0)
        .fill(theme::raised())
        .group_opacity(0.0, 1.0)
        .children(pin)
        .children(bell)
        .child(settles)
}

/// The workspace with no thread open.
pub fn empty(s: &State, width: f32) -> El {
    let name = s.profile();
    let settled = name.map_or(0, |name| inbox(s, name, only(s, name), "").settled.len());
    let title = name.map_or_else(|| "Inbox".to_owned(), |name| format!("{name} · Inbox"));
    let (glyph, head, said) = if settled > 0 {
        let count = format!("All {settled} settled thread{} are tucked away in the sidebar.", if settled == 1 { "" } else { "s" });
        (&icons::CIRCLE_CHECK, "Inbox zero", format!("{count} Start a new thread or switch back to the kanban board anytime."))
    } else {
        (&icons::INBOX, "No active threads", "Start a new thread to launch an agent, or switch to the kanban view to browse boards and columns.".into())
    };
    let kanban = |key: &str, title: &str, kind| {
        let look = Look { icon: Some(&icons::KANBAN), ..Look::default() };
        ui::button(key, title, kind, look).on_press(|s: &mut State| sidebar::set_mode(s, false))
    };
    let new = ui::button("empty/new", "New thread", Kind::Primary, Look { icon: Some(&icons::PLUS), ..Look::default() });
    let new = new.on_press(|s: &mut State, tx: &mut Tx| new_task::open(s, Status::Todo, tx));
    let bar =
        row().key("bar").w_full().h(48.0).px(16.0).items_center().child(text(title).font(type_::NAV).color(theme::muted())).child(spacer()).child(kanban(
            "empty/kanban",
            "Kanban view",
            Kind::Ghost,
        ));
    let words = if s.board.loaded {
        col()
            .items_center()
            .gap(12.0)
            .max_w(420.0)
            .child(ui::icon(glyph, 26.0, theme::faint()))
            .child(text(head).role("heading").font(TextStyle::new(15.0, 600.0)).color(theme::fg()))
            .child(text(said).font(type_::BODY).color(theme::muted()).w_full().wrap().align(rune::Align::Center))
            .child(row().gap(8.0).child(new).child(kanban("empty/switch", "Switch to Kanban", Kind::Secondary)))
    } else {
        col().child(ui::spinner(22.0, theme::accent()))
    };
    col().w(width).h_full().fill(theme::bg()).child(bar).child(ui::line()).child(col().w_full().grow(1.0).center().padding(24.0).child(words))
}

/// What can be done with a task that the sidebar lists.
pub fn menu(s: &State, t: &TaskRef, [x, y]: [f32; 2], layer: &mut Vec<El>) {
    let Some(task) = s.task(t) else { return };
    let closes = |s: &mut State, _: &mut Tx| {
        if matches!(s.over, Some(Over::MarkedMenu(..))) {
            (s.over, s.kanban.sub) = (None, None);
        }
    };
    let asks = |ask: Ask| move |s: &mut State, tx: &mut Tx| dialogs::open(s, ask.clone(), tx);
    let does = |label: &str, key: &str, act: fn(&mut State, &TaskRef)| {
        let t = t.clone();
        MenuItem::new(label).key(key).on_select_tx(move |s: &mut State, tx: &mut Tx| {
            s.close_over(tx);
            act(s, &t);
        })
    };
    let star = does(if task.starred { "Unstar" } else { "Star" }, "star", |s, t| {
        let starred = s.task(t).is_some_and(|t| t.starred);
        s.update_task(t, json!({ "starred": !starred }));
    });
    let remind = sub_menu(s, "Remind me", "remind", Some(dialogs::bell()), dialogs::remind_items(s, t));
    let title = menu_icon(MenuItem::new("Set title…").key("title"), &icons::PENCIL).on_select_tx(asks(Ask::Title(t.clone())));
    let of = task.reminder.as_ref().filter(|r| !r.is_empty()).map_or_else(|| task.key.clone(), |r| format!("{} · {r}", task.key));
    let mut menu =
        Menu::new("marked-menu").label(format!("{} {}", task.key, task.title)).at(x, y).open(true).min_width(210.0).on_close_tx(closes).group_label(of);
    if !s.prefs.threads {
        return menu.item(menu_icon(star, &icons::STAR)).item(remind).separator().item(title).build_overlay(&ui::kit(), layer);
    }
    let settled = task.settled_at.is_some();
    let settles = does(if settled { "Move back to inbox" } else { "Settle" }, "settle", |s, t| {
        let settled = s.task(t).is_some_and(|t| t.settled_at.is_some());
        settle(s, t, !settled);
    });
    menu = menu
        .item(menu_icon(settles, &icons::INBOX))
        .separator()
        .item(sub_menu(s, "Kanban status", "move", Some(&icons::ARROW_RIGHT), move_items(t, task)))
        .item(menu_icon(star, &icons::STAR))
        .item(remind)
        .separator()
        .item(title);
    if task.kind == "task" && !Facts::of(task).lasting {
        menu = menu.item(menu_icon(MenuItem::new("Move to project…").key("project"), &icons::FOLDER_INPUT).on_select_tx(asks(Ask::Move(t.clone()))));
    }
    if let Some(n) = crate::compare::count(s, task) {
        let (to, item) = (t.clone(), MenuItem::new(format!("Compare all {n} from its prompt")).key("compare"));
        menu = menu.item(menu_icon(item, &icons::GIT_COMPARE_ARROWS).on_select_tx(move |s: &mut State, _: &mut Tx| crate::compare::open(s, to.clone())));
    }
    if let Some(p) = s.project_of(task) {
        let to = Scope::Project { host: p.host_id.clone(), id: p.id.clone() };
        let item = menu_icon(MenuItem::new(format!("Open {} board", p.name)).key("board"), &icons::KANBAN);
        menu = menu.separator().item(item.on_select_tx(move |s: &mut State, tx: &mut Tx| {
            s.close_over(tx);
            s.shut_task();
            s.prefer(|p| p.threads = false);
            s.show(to.clone());
        }));
    }
    menu.separator()
        .item(menu_icon(MenuItem::new("Delete…").key("delete").danger(true), &icons::TRASH_2).on_select_tx(asks(Ask::Delete(t.clone()))))
        .build_overlay(&ui::kit(), layer);
}
