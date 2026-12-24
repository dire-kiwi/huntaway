//! The board of columns (apps/web/src/components/board): its header, the cards, and what moving one does.

use std::collections::HashMap;
use std::f32::consts::FRAC_PI_2;
use std::rc::Rc;
use std::sync::Arc;

use huntaway_client::logic::badges::resolution_label;
use huntaway_client::logic::board::{agent_waiting, iso, status_label, unread_in_review};
use huntaway_client::logic::details::Facts;
use huntaway_client::logic::details::key_list;
use huntaway_client::logic::kanban::{self, Columns, QUEUE, Scope, drop_position, duration, is_archived, time_ago};
use huntaway_client::logic::query::{Query, Sort};
use huntaway_client::logic::relations::{Stack, stacks};
use huntaway_client::logic::sidebar::{group_projects, host_has};
use huntaway_client::logic::stacks::{Entry, Merge, entries, merge_check};
use huntaway_client::logic::thread::held_todos;
use huntaway_client::logic::time::is_due;
use huntaway_client::model::{Status, Task};
use rune::tok::TextStyle;
use rune::{Align, Cx, DragAutoScroll, El, PayloadHover, PayloadHoverPhase, PointerPress, Side, TextEdit, Tx, col, el, memo, row, spacer, text};
use rune_kit::{Menu, MenuEntry, MenuItem};
use serde_json::{Value, json};

use crate::badges::{self, Asked as Said};
use crate::controls::{ROOMY, WIDE, opens};
use crate::dialogs::{self, Ask, menu_icon};
use crate::page::{PROJECT_ASSISTANTS, Page};
use crate::pens::{self, Shows};
use crate::prefs::View;
use crate::stack::{self, Dragged};
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{controls, details, gallery, graph, icons, lasso, list, new_task, project, sidebar};

pub const HEADER: f32 = 48.0;
const GAP: f32 = 12.0;
const EDGE: f32 = 16.0;
const COLUMN: f32 = 240.0;
const STRIP: f32 = 40.0;

/// Where a card that is dragged would go.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    to: Status,
    /// The card it would stand before.
    before: Option<String>,
    /// The pen whose lane it is in, by its key.
    lane: Option<String>,
}

#[derive(Default)]
pub struct Ui {
    pub error: Option<String>,
    /// Moves to Done that wait for the host to say whether the task's work is merged, and then to be asked about
    /// ([`Over::Unmerged`]): the last one of each task.
    pub unmerged: Vec<Asked>,
    pub drop: Option<Spot>,
    /// The stack whose card is dragged, by its key.
    pub stack: Option<String>,
    /// The pen whose tab a card is dragged over, by its key; the empty one for no pen.
    pub over_pen: Option<String>,
    /// A card is dragged over the reminders.
    over_bin: bool,
    /// What each board is narrowed to.
    pub queries: HashMap<Scope, Query>,
    /// The tasks that something is to be done with together.
    pub picked: Vec<TaskRef>,
    /// The path that is being drawn round some.
    pub lasso: Option<lasso::Lasso>,
    /// The open submenu of the open menu.
    pub sub: Option<&'static str>,
    pub search: TextEdit,
    /// Which of what the search found Enter opens.
    pub hit: usize,
}

impl Ui {
    /// The board shows another project's tasks.
    pub fn left(&mut self) {
        let (unmerged, queries) = (std::mem::take(&mut self.unmerged), std::mem::take(&mut self.queries));
        *self = Self { unmerged, queries, ..Self::default() };
    }

    pub fn leave_search(&mut self) {
        (self.search, self.hit) = (TextEdit::default(), 0);
    }

    pub fn is_over(&self, to: Status, lane: Option<&str>) -> bool {
        self.drop.as_ref().is_some_and(|at| at.to == to && at.lane.as_deref() == lane)
    }

    /// The card that is dragged would stand before `t`.
    pub fn goes_before(&self, t: &Task) -> bool {
        self.drop.as_ref().is_some_and(|at| at.before.as_ref() == Some(&t.id))
    }
}

/// A card on its way to a column.
#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    pub task: TaskRef,
    pub to: Status,
    /// The card it goes before; the column's end without one.
    pub before: Option<String>,
    /// How a done task ended.
    pub resolution: Option<&'static str>,
    /// Even with its todos open.
    pub anyway: bool,
    /// It was taken from the reminders: it has none any more.
    pub wakes: bool,
}

impl Move {
    pub fn to(task: TaskRef, to: Status) -> Self {
        Self { task, to, before: None, resolution: None, anyway: false, wakes: false }
    }
}

/// A move to Done that is held up for the task's unmerged work.
#[derive(Clone, Debug)]
pub struct Asked {
    pub to: Move,
    /// Where the task was. Once it is elsewhere, the move is overtaken.
    pub from: Status,
    /// The host has said that there is some.
    pub unmerged: bool,
    call: Rc<()>,
}

impl Asked {
    pub fn new(to: Move, from: Status) -> Self {
        Self { to, from, unmerged: false, call: Rc::new(()) }
    }
}

impl PartialEq for Asked {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.call, &other.call)
    }
}

/// How a task ends, and what that is called.
pub const ENDS: [(&str, &str); 3] = [("done", "Done"), ("not_done", "Not done"), ("wont_fix", "Won't fix")];

/// The cards of the board that is shown: all there are, and what is left of them.
pub struct Seen {
    pub all: Columns,
    pub shown: Columns,
    pub query: Query,
    /// Those of the columns; none where each level has its own card anyway.
    pub stacks: Rc<[Arc<Stack>]>,
    entries: Vec<(Status, Vec<Entry>)>,
    pub tabs: Vec<huntaway_client::logic::pens::Tab>,
    pub shows: Shows,
}

impl Seen {
    pub fn of(s: &State) -> Self {
        let mut tasks = s.scope().map_or_else(Vec::new, |scope| scope.tasks(&s.board));
        let (tabs, shows) = pens::shown(s);
        match &shows {
            Shows::All => {}
            Shows::Pen(i) => tasks.retain(|t| tabs[*i].has(t)),
            Shows::Lanes(lanes) => tasks.retain(|t| lanes.iter().any(|i| tabs[*i].has(t))),
        }
        let columns = s.prefs.view == View::Board;
        let mut found = if columns && !matches!(shows, Shows::Lanes(_)) { stacks(&tasks) } else { Vec::new() };
        found.sort_by_cached_key(Stack::key);
        let found: Rc<[Arc<Stack>]> = found.into_iter().map(Arc::new).collect();
        let (query, sort) = (s.query(), s.prefs.sort);
        let all = Columns::new(tasks, s.now);
        let shown = all.shown(&query, sort, columns.then_some(s.now));
        let gathered: Vec<_> = found.iter().filter(|st| s.prefs.gathers(st)).cloned().collect();
        let entries = entries(&shown, &gathered, &query, sort, s.now);
        Self { all, shown, query, stacks: found, entries, tabs, shows }
    }

    fn entries(&self, status: Status) -> &[Entry] {
        self.entries.iter().find(|(at, _)| *at == status).map_or(&[], |(_, all)| all)
    }
}

/// The column `m` goes to without the moved card, and the place it would take there: before the card it was dropped on,
/// else after the last one that is shown.
fn place(s: &State, m: &Move) -> (Vec<Arc<Task>>, usize) {
    let seen = Seen::of(s);
    let column: Vec<_> = seen.all.of(m.to).iter().filter(|t| TaskRef::of(t) != m.task).cloned().collect();
    let at = |id: &str| column.iter().position(|t| t.id == id);
    let last = seen.entries(m.to).iter().rev().map(|e| &e.task).find(|t| TaskRef::of(t) != m.task);
    let at = m.before.as_deref().and_then(at).or_else(|| last.and_then(|t| at(&t.id)).map(|i| i + 1)).unwrap_or(column.len());
    (column, at)
}

/// `t` left the board for the archive, and a move to Done brings it back.
fn comes_back(s: &State, t: &Task, to: Status) -> bool {
    to == Status::Done && is_archived(t, s.now)
}

/// Moves a card, after asking about what the move would leave undone.
pub fn start(s: &mut State, m: Move) {
    s.over = None;
    let Some(task) = s.task(&m.task).cloned() else { return };
    let stays = task.status == m.to && !comes_back(s, &task, m.to);
    if m.before.as_ref() == Some(&task.id) || (stays && m.resolution.is_some_and(|r| task.resolution.as_deref() == Some(r))) {
        return;
    }
    if stays && m.resolution.is_none() && !m.wakes {
        if s.prefs.sort != Sort::Manual {
            return;
        }
        let (column, at) = place(s, &m);
        let (position, moves) = drop_position(&column, at);
        let between =
            |a: Option<&Arc<Task>>, b: Option<&Arc<Task>>| a.is_none_or(|a| a.position < task.position) && b.is_none_or(|b| task.position < b.position);
        if position == task.position && moves.is_empty() || between(at.checked_sub(1).and_then(|i| column.get(i)), column.get(at)) {
            return;
        }
    }
    s.kanban.error = None;
    s.kanban.unmerged.retain(|asked| asked.to.task != m.task);
    if !m.anyway && !held_todos(&task, m.to).is_empty() {
        s.over = Some(Over::Held(m));
        return;
    }
    // One that ends without being merged leaves those that go to it without a place to go.
    let leaves = !stays && m.to == Status::Done && m.resolution.is_some_and(|r| r != "done") && !waiting_on(s, &task).0.is_empty();
    if leaves {
        s.over = Some(Over::Unmerged(Asked::new(m, task.status)));
        return;
    }
    let could_merge = m.resolution.is_none_or(|r| r == "done") && task.kind == "task" && task.project_id.is_some() && task.task_type.is_none();
    match s.client.clone().filter(|_| m.to == Status::Done && !stays && could_merge) {
        None => go(s, &m),
        Some(client) => {
            let answer = client.call(&task.host_id, "tasks.unmerged", json!({ "id": task.id }));
            let asked = Asked::new(m, task.status);
            s.kanban.unmerged.push(asked.clone());
            s.when(answer, move |s, answer, _| {
                // The task was moved again since: that move is what counts.
                let Some(at) = s.kanban.unmerged.iter().position(|a| *a == asked) else { return };
                // A host that can't say doesn't hold the move up.
                if answer.is_ok_and(|a| a["unmerged"] == true) {
                    s.kanban.unmerged[at].unmerged = true;
                    return;
                }
                s.kanban.unmerged.remove(at);
                if s.task(&asked.to.task).is_some_and(|t| t.status != asked.to.to) {
                    go(s, &asked.to);
                }
            });
        }
    }
}

/// Makes the move that nothing holds up any more.
fn go(s: &mut State, m: &Move) {
    let Some(task) = s.task(&m.task).cloned() else { return };
    let mut patch = json!({ "status": m.to });
    let back = comes_back(s, &task, m.to);
    if back {
        patch["done_at"] = iso(crate::now()).into();
    }
    if m.wakes {
        patch["remind_at"] = Value::Null;
    }
    if back || task.status != m.to || m.resolution.is_none() {
        let (column, at) = place(s, m);
        let (position, moves) = drop_position(&column, at);
        patch["position"] = position.into();
        for (neighbour, position) in moves {
            // Each on its own host: a profile's columns have tasks of several.
            s.update_task(&TaskRef::of(&neighbour), json!({ "position": position }));
        }
    }
    if let Some(how) = m.resolution {
        patch["resolution"] = how.into();
    }
    if m.anyway {
        patch["todos_override"] = true.into();
    }
    s.kanban.error = None;
    let starts = kanban::starts_agent(&task, m.to, s.host(&task.host_id));
    let Some(client) = s.client.clone() else { return };
    let moved = client.update_task(&task.host_id, &task.id, patch);
    s.when(moved, move |s, answer, _| match answer {
        Err(why) => s.say_refused(&TaskRef::of(&task), why.text),
        Ok(_) if starts => {
            let answer = client.call(&task.host_id, "tasks.send", json!({ "id": task.id, "text": "" }));
            s.when(answer, move |s, answer, _| {
                if let Err(why) = answer {
                    s.say_refused(&TaskRef::of(&task), why.text);
                }
            });
        }
        Ok(_) => s.reread(&["git.mergeWork"]),
    });
}

/// A call whose refusal is said over the board.
pub fn call(s: &mut State, host: &str, method: &str, payload: Value) {
    let Some(client) = s.client.clone() else { return };
    s.when(client.call(host, method, payload), |s, answer, _| {
        if let Err(why) = answer {
            s.kanban.error = Some(why.text);
        }
    });
}

pub fn view(s: &State, width: f32, cx: &mut Cx<State>) -> El {
    let seen = Seen::of(s);
    let error = s.kanban.error.as_ref().map(|why| ui::error_bar("board/error", why, |s| s.kanban.error = None));
    let body = match s.scope() {
        None if s.board.loaded => col().w_full().grow(1.0).center().child(ui::prose("This board has no profile yet.").w(280.0)),
        None => col().w_full().grow(1.0).center().child(ui::spinner(22.0, theme::accent())),
        Some(_) => match (s.prefs.view, &seen.shows) {
            (View::List, _) => list::view(s, &seen, width),
            (View::Graph, _) => graph::view(s, &seen, width),
            (View::Board, Shows::Lanes(lanes)) => lanes_view(s, &seen, lanes, width),
            (View::Board, _) => kanban_view(s, &seen, width, cx).key("board/columns"),
        },
    };
    let controls = (width < WIDE && s.scope().is_some())
        .then(|| row().key("board/controls").w_full().items_center().gap(6.0).px(20.0).py(6.0).children(controls::query_controls(s, &seen.query)));
    col()
        .w(width)
        .h_full()
        .fill(theme::bg())
        .child(header(s, &seen, width))
        .child(ui::line())
        .children(controls)
        .children(controls::chips(s, &seen))
        .children(pens::bar(s, &seen))
        .children(notice(s))
        .children(error)
        .child(body)
        .children(picked_bar(s))
        .children(lasso::view(s))
        .on_drag(lasso::drag)
}

/// What is done with the tasks that are picked.
fn picked_bar(s: &State) -> Option<El> {
    let first = s.kanban.picked.first()?.clone();
    let count = s.kanban.picked.len();
    let pen = ui::button("picked-menu-trigger", "Pen", Kind::Secondary, Look { icon: Some(&icons::FENCE), ..Look::default() });
    let pen = pen.on_press(move |s: &mut State| {
        s.kanban.sub = None;
        s.over = Some(Over::Picked(first.clone()));
    });
    let clear = ui::button("picked/clear", "Clear", Kind::Ghost, Look::default()).on_press(|s: &mut State| s.kanban.picked.clear());
    let said = text(format!("{count} task{} picked", if count == 1 { "" } else { "s" })).font(type_::SMALL).color(theme::fg());
    Some(
        row()
            .key("picked")
            .w_full()
            .items_center()
            .gap(8.0)
            .px(20.0)
            .py(8.0)
            .fill(theme::panel())
            .child(said)
            .child(text("Ctrl+click picks more, Ctrl+drag beside the cards draws round some, Escape clears").font(type_::FAINT).color(theme::faint()))
            .child(spacer())
            .child(pen)
            .child(clear),
    )
}

/// The pens that the picked tasks can go in.
pub fn picked_menu(s: &State, first: &TaskRef, layer: &mut Vec<El>) {
    let mut menu =
        Menu::new("picked-menu").label("Pen").open(true).min_width(200.0).focus_return("picked-menu-trigger").on_close_tx(|s: &mut State, _: &mut Tx| {
            if matches!(s.over, Some(Over::Picked(_))) {
                s.over = None;
            }
        });
    for item in pens::menu_items(s, first) {
        menu = menu.item(item);
    }
    menu.build_overlay(&ui::kit(), layer);
}

fn header(s: &State, seen: &Seen, width: f32) -> El {
    let title = match s.scope() {
        Some(Scope::Project { host, id }) => s.board.projects.iter().find(|p| p.host_id == host && p.id == id).map(|p| {
            let path = text(p.repo_path.clone()).font(TextStyle::new(11.5, 400.0).mono()).color(theme::faint()).shrink().truncate_head();
            (sidebar::key_chip(p), p.name.clone(), path)
        }),
        Some(Scope::Group { host, name }) => {
            let projects = group_projects(&s.board, &host, &name);
            let where_ = (s.board.hosts.len() > 1)
                .then(|| s.host(&host))
                .flatten()
                .map(|h| text(format!("{} ·", h.name)).font(TextStyle::new(12.0, 400.0)).color(theme::faint()));
            let count = projects.len();
            let links = projects.iter().enumerate().map(|(i, p)| {
                let to = Scope::Project { host: p.host_id.clone(), id: p.id.clone() };
                let said = if i + 1 < count { format!("{},", p.name) } else { p.name.clone() };
                ui::tap(format!("board/group/{}", p.id), format!("Open the {} board", p.name))
                    .hover_brightness(1.4)
                    .child(text(said).font(TextStyle::new(12.0, 400.0)).color(theme::faint()))
                    .on_press(move |s: &mut State| s.show(to.clone()))
            });
            let more = row().shrink().items_center().gap(4.0).clip_rounded(0.0).children(where_).children(links);
            Some((ui::icon(&icons::FOLDER, 16.0, theme::muted()), name, more))
        }
        Some(Scope::Profile(name)) => {
            let of = |p: &&huntaway_client::model::Profile| p.name == name;
            let count =
                s.board.profiles.iter().filter(of).flat_map(|f| s.board.projects.iter().filter(|p| p.host_id == f.host_id && p.profile_id == f.id)).count();
            let said = text(format!("{count} project{}", if count == 1 { "" } else { "s" })).font(TextStyle::new(12.0, 400.0)).color(theme::faint());
            Some((sidebar::avatar(&name, true), name, said))
        }
        None => None,
    };
    let title = title.map(|(mark, name, more)| {
        let name = text(name).role("heading").font(type_::TITLE).color(theme::fg()).truncate();
        row().key("title").w(0.0).grow(1.0).items_center().gap(10.0).child(mark).child(name).children((width > 760.0).then_some(more))
    });
    let board = s.prefs.view == View::Board && s.scope().is_some();
    let bins = if board { vec![reminders_button(s, seen, width), queue_button(s, seen, width)] } else { Vec::new() };
    let controls = if width >= WIDE && s.scope().is_some() { controls::query_controls(s, &seen.query) } else { Vec::new() };
    let new = ui::button("board/new", "New task", Kind::Primary, Look { icon: Some(&icons::PLUS), ..Look::default() })
        .on_press(|s: &mut State, tx: &mut Tx| new_task::open(s, Status::Todo, tx));
    let project = match s.scope() {
        Some(Scope::Project { host, id }) => Some((host, id)),
        _ => None,
    };
    let settings = project.as_ref().map(|(host, id)| project::opener(host, id));
    let images = project.as_ref().filter(|(host, _)| s.host(host).is_some_and(|h| host_has(h, "images"))).map(|(host, id)| gallery::opener(host, id));
    let helper = project.filter(|(host, _)| s.host(host).is_some_and(|h| host_has(h, PROJECT_ASSISTANTS))).map(|(host, id)| {
        let page = Page::ProjectAssistant { host, id };
        let help = "The project's assistant: a lasting conversation about it, its tasks and its open work";
        ui::icon_button("board/assistant", "The project's assistant", &icons::BOT, 28.0).help(help).on_press(move |s: &mut State| s.visit(page.clone()))
    });
    // A group without projects only has its old tasks.
    let plans = !matches!(s.scope(), Some(Scope::Group { host, name }) if group_projects(&s.board, &host, &name).is_empty());
    row()
        .key("board/header")
        .w_full()
        .h(HEADER)
        .items_center()
        .gap(6.0)
        .px(20.0)
        .children(title.or_else(|| Some(spacer().key("title"))))
        .children(bins)
        .children(controls)
        .children((!seen.stacks.is_empty()).then(|| controls::stacks_switch(s, width)))
        .child(controls::view_toggle(s, width))
        .children(helper)
        .children(images)
        .children(settings)
        .children(plans.then_some(new))
}

/// Why a group's board has no project to plan in.
fn notice(s: &State) -> Option<El> {
    let Some(Scope::Group { host, name }) = s.scope().filter(|_| s.board.loaded) else { return None };
    let said = format!(
        "{name} has no projects any more, so only its group tasks are left. Their agents can still run, and you can delete them; put a project back in \
         the group to plan in it again."
    );
    let none = group_projects(&s.board, &host, &name).is_empty();
    none.then(|| row().key("board/notice").role("status").w_full().px(20.0).py(8.0).child(text(said).font(type_::SMALL).color(theme::muted()).w_full().wrap()))
}

fn bin(key: &str, title: &str, mark: El, words: Option<&str>, count: usize, hot: bool) -> El {
    ui::tap(key, title)
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .radius(6.0)
        .fill(if hot { theme::accent().alpha(0.1) } else { theme::panel() })
        .border(1.0, if hot { theme::accent().alpha(0.6) } else { theme::line() })
        .hover(theme::hover())
        .help(title)
        .child(mark)
        .children(words.map(|w| text(w.to_owned()).font(type_::BUTTON).color(theme::muted())))
        .child(text(count.to_string()).font(TextStyle::new(12.0, 400.0)).color(if count > 0 { theme::fg() } else { theme::faint() }))
}

fn queue_button(s: &State, seen: &Seen, width: f32) -> El {
    let ready: usize = seen.entries(QUEUE).iter().map(|e| e.stack.as_ref().map_or(1, |st| st.open().count())).sum();
    let mark = ui::status_icon(QUEUE, 13.0);
    let button =
        bin("board/queue", &format!("Ready for merge, {ready}"), mark, (width > 760.0).then_some("Ready for merge"), ready, s.kanban.is_over(QUEUE, None));
    target(button.on_press(opens(Over::Queue)), QUEUE, None, None)
}

/// The tasks that wait for their reminder. A card that is dropped on it is asked when to remind of it.
fn reminders_button(s: &State, seen: &Seen, width: f32) -> El {
    let all = seen.all.reminders(&seen.query);
    let due = all.iter().filter(|t| is_due(t.remind_at.as_deref(), s.now)).count();
    let ink = if due > 0 { theme::amber() } else { theme::muted() };
    let mark = ui::icon(if due > 0 { &icons::BELL_RING } else { &icons::BELL }, 13.0, ink);
    let title = if due > 0 { format!("Reminders, {}, {due} due", all.len()) } else { format!("Reminders, {}", all.len()) };
    bin("board/reminders", &title, mark, (width >= ROOMY).then_some("Reminders"), all.len(), s.kanban.over_bin)
        .on_press(opens(Over::Reminders))
        .accepts_payload(|_: &State, p| p.is::<TaskRef>())
        .on_payload_hover(|s: &mut State, h: &PayloadHover, _: &mut Tx| s.kanban.over_bin = h.phase() != PayloadHoverPhase::Leave)
        .on_payload_drop_as(|s: &mut State, t: &TaskRef, _, _: &mut Tx| {
            s.kanban.over_bin = false;
            s.over = Some(Over::Remind(t.clone()));
        })
}

/// Takes the cards that are dropped on `e`: before the card `before`, or at the end of the column. In the lane of a pen
/// they go in that pen too.
pub fn target(e: El, to: Status, lane: Option<&Rc<(String, String)>>, before: Option<(String, Option<String>)>) -> El {
    let (at, over, into) = (before.clone(), lane.cloned(), lane.cloned());
    let shape = e
        .accepts_payload(|_: &State, p| p.is::<TaskRef>() || p.is::<Dragged>())
        .on_payload_hover(move |s: &mut State, h: &PayloadHover, _: &mut Tx| {
            let placed = s.prefs.sort == Sort::Manual && s.kanban.stack.is_none();
            let now = match (h.phase(), h.point()) {
                (PayloadHoverPhase::Leave, _) | (_, None) => None,
                (_, Some(p)) => Some(Spot { to, before: side(&at, p.y, p.h).filter(|_| placed), lane: over.as_ref().map(|l| l.0.clone()) }),
            };
            if s.kanban.drop != now {
                s.kanban.drop = now;
            }
        })
        .on_payload_drop_as(move |s: &mut State, t: &TaskRef, p, _: &mut Tx| {
            s.kanban.drop = None;
            if let Some(lane) = &into {
                pens::put(s, std::slice::from_ref(t), Some(&lane.1));
            }
            let wakes = s.prefs.view == View::Board && s.task(t).is_some_and(|t| t.remind_at.is_some() && !is_due(t.remind_at.as_deref(), s.now));
            let before = side(&before, p.y, p.h).filter(|_| s.prefs.sort == Sort::Manual);
            start(s, Move { before, wakes, ..Move::to(t.clone(), to) });
        });
    shape.on_payload_drop_as(move |s: &mut State, of: &Dragged, _, _: &mut Tx| {
        (s.kanban.drop, s.kanban.stack) = (None, None);
        if to == QUEUE {
            stack::merge(s, &of.0);
        }
    })
}

/// The card a drop at `y` of a card `h` high goes before: this one from its upper half, the next one from its lower.
fn side(card: &Option<(String, Option<String>)>, y: f32, h: f32) -> Option<String> {
    let (this, next) = card.as_ref()?;
    if y < h / 2.0 { Some(this.clone()) } else { next.clone() }
}

fn as_strip(status: Status, count: usize, backlog_open: bool) -> bool {
    match status {
        Status::Backlog => !backlog_open,
        Status::Todo | Status::NeedsAttention => count == 0,
        _ => false,
    }
}

/// How wide a column is, with so many of them folded.
fn column_width(width: f32, strips: usize) -> f32 {
    let (all, strips) = (kanban::COLUMNS.len() as f32, strips as f32);
    let room = width - 2.0 * EDGE - GAP * (all - 1.0) - STRIP * strips;
    (room / (all - strips)).floor().max(COLUMN)
}

/// The columns that a filter leaves.
fn shown_columns(seen: &Seen) -> Vec<Status> {
    kanban::COLUMNS.into_iter().filter(|c| seen.query.shows_status(*c)).collect()
}

fn shape_of(status: Status, over: bool) -> El {
    col()
        .key(format!("column/{}", status_label(status)))
        .role("group")
        .label(status_label(status))
        .radius(12.0)
        .fill(if over { theme::tint(theme::panel(), theme::accent(), 0.03) } else { theme::column() })
        .border(1.0, if over { theme::accent().alpha(0.4) } else { theme::line().alpha(0.7) })
}

fn kanban_view(s: &State, seen: &Seen, width: f32, cx: &mut Cx<State>) -> El {
    let _ = cx;
    let columns = shown_columns(seen);
    let strip = |status| as_strip(status, seen.entries(status).len(), s.prefs.backlog || seen.query.shows_only(status));
    let strips = columns.iter().filter(|c| strip(**c)).count() + kanban::COLUMNS.len() - columns.len();
    let each = if columns.len() == kanban::COLUMNS.len() {
        column_width(width, strips)
    } else {
        let folded = columns.iter().filter(|c| strip(**c)).count() as f32;
        let wide = (columns.len() as f32 - folded).max(1.0);
        ((width - 2.0 * EDGE - GAP * (columns.len() as f32 - 1.0) - STRIP * folded) / wide).floor().clamp(COLUMN, 420.0)
    };
    let all = columns.into_iter().map(|status| {
        let cards = seen.entries(status);
        let shape = shape_of(status, s.kanban.is_over(status, None)).h_full();
        if strip(status) {
            return target(shape.w(STRIP).child(strip_view(status, cards.len())), status, None, None);
        }
        let body = shape.w(each).child(column_head(status, cards.len())).children(refused_stack(s, status)).child(cards_view(s, seen, status, each));
        target(body, status, None, None)
    });
    row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll_x()
        .scroll_x_wheel(true)
        .scroll_drag_auto_scroll(DragAutoScroll::new(48.0, 900.0))
        .child(row().h_full().gap(GAP).padding(EDGE).children(all))
}

/// Why the stack that is dragged over a column can't go there.
fn refused_stack(s: &State, status: Status) -> Option<El> {
    let key = s.kanban.stack.as_ref().filter(|_| s.kanban.is_over(status, None))?;
    let why = if status == QUEUE {
        match merge_check(&s.board, &stack::by_key(s, key)?) {
            Merge::Ready => return None,
            Merge::No { why, .. } => format!("The stack can't merge yet. {why}"),
        }
    } else {
        "A gathered stack only moves to Ready for merge, which merges it. Spread it to move one of its levels.".into()
    };
    let said = text(why).font(type_::SMALL).color(theme::amber_ink()).w_full().wrap();
    Some(
        row()
            .key("refused")
            .w_full()
            .px(8.0)
            .pt(4.0)
            .child(row().w_full().px(8.0).py(6.0).radius(6.0).border(1.0, theme::status(Status::NeedsAttention).alpha(0.4)).child(said)),
    )
}

/// A row of columns for each pen.
fn lanes_view(s: &State, seen: &Seen, lanes: &[usize], width: f32) -> El {
    let columns = shown_columns(seen);
    let strip = |status| as_strip(status, seen.shown.of(status).len(), s.prefs.backlog);
    let each = column_width(width, columns.iter().filter(|c| strip(**c)).count());
    let heads = columns.iter().map(|status| {
        let (status, count) = (*status, seen.shown.of(*status).len());
        let shape = row().key(format!("lanes/{}", status_label(status))).h(38.0).radius(12.0).fill(theme::column()).border(1.0, theme::line().alpha(0.7));
        if strip(status) {
            let opens = status == Status::Backlog;
            let mark = ui::tap(format!("column/{}/open", status_label(status)), status_label(status))
                .center()
                .size(STRIP, 36.0)
                .help(format!("{}: {count}", status_label(status)));
            let mark = mark.child(ui::status_icon(status, 14.0));
            return shape.w(STRIP).child(if opens { mark.on_press(|s: &mut State| s.prefer(|p| p.backlog = true)) } else { mark });
        }
        shape.w(each).child(column_head(status, count).pt(0.0).h(36.0))
    });
    let lane = |i: &usize| {
        let tab = &seen.tabs[*i];
        let of = Rc::new((tab.key.clone(), tab.name.clone()));
        let open = !pens::is_folded(s, &tab.key);
        let tasks = |status: Status| seen.shown.of(status).iter().filter(|t| tab.has(t)).cloned().collect::<Vec<_>>();
        let count: usize = columns.iter().map(|c| tasks(*c).len()).sum();
        let key = tab.key.clone();
        let head = ui::tap(format!("lane/{}/fold", tab.key), format!("The {} pen", tab.name))
            .a11y_selected(open)
            .h(26.0)
            .gap(6.0)
            .px(4.0)
            .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 13.0, theme::faint()))
            .child(ui::icon(&icons::FENCE, 13.0, pens::color(tab.color)))
            .child(text(tab.name.clone()).font(TextStyle::new(12.5, 500.0)).color(theme::fg()))
            .child(text(count.to_string()).font(TextStyle::new(12.0, 400.0)).color(theme::faint()))
            .on_press(move |s: &mut State| pens::fold(s, &key));
        let row_ = open.then(|| {
            row().gap(GAP).items_stretch().children(columns.iter().map(|status| {
                let (status, tasks) = (*status, tasks(*status));
                let shape = shape_of(status, s.kanban.is_over(status, Some(&tab.key))).min_h(56.0);
                if strip(status) {
                    let count = text(tasks.len().to_string()).font(TextStyle::new(12.0, 400.0)).color(theme::faint());
                    return target(shape.w(STRIP).items_center().pt(8.0).child(count), status, Some(&of), None);
                }
                let ends =
                    s.kanban.is_over(status, Some(&tab.key)) && s.kanban.drop.as_ref().is_some_and(|at| at.before.is_none()) && s.prefs.sort == Sort::Manual;
                let slots = tasks.iter().enumerate().map(|(i, t)| {
                    let before = s.kanban.is_over(status, Some(&tab.key)) && s.kanban.goes_before(t);
                    let slot = col()
                        .key(format!("{}/{}", t.host_id, t.id))
                        .w_full()
                        .gap(8.0)
                        .children(before.then(|| drop_line(status).key("before")))
                        .child(card(s, t, each - 16.0));
                    target(slot, status, Some(&of), Some((t.id.clone(), tasks.get(i + 1).map(|t| t.id.clone()))))
                });
                let shape = shape.w(each).padding(8.0).gap(8.0).children(slots).children(ends.then(|| drop_line(status).key("after")));
                target(shape, status, Some(&of), None)
            }))
        });
        col().key(format!("lane/{}", tab.key)).gap(6.0).child(head).children(row_)
    };
    let nothing = lanes.is_empty().then(|| dialogs::hint(pens::no_lanes(s)).key("no-lanes"));
    let body = col().gap(12.0).padding(EDGE).child(row().key("heads").gap(GAP).children(heads)).children(nothing).children(lanes.iter().map(lane));
    ui::scroller("board/lanes").grow(1.0).scroll_drag_auto_scroll(DragAutoScroll::new(36.0, 700.0)).child(row().w_full().scroll_x().child(body))
}

fn column_head(status: Status, count: usize) -> El {
    let label = status_label(status);
    let adds = matches!(status, Status::Backlog | Status::Todo).then(|| {
        ui::icon_button(format!("column/{label}/new"), &format!("New task in {label}"), &icons::PLUS, 24.0)
            .on_press(move |s: &mut State, tx: &mut Tx| new_task::open(s, status, tx))
    });
    let folds = (status == Status::Backlog)
        .then(|| ui::icon_button("column/fold", "Collapse the backlog", &icons::CHEVRON_LEFT, 24.0).on_press(|s: &mut State| s.prefer(|p| p.backlog = false)));
    row()
        .key("head")
        .w_full()
        .items_center()
        .gap(8.0)
        .px(12.0)
        .pt(8.0)
        .h(38.0)
        .child(ui::status_icon(status, 14.0))
        .child(text(label).role("heading").font(TextStyle::new(12.5, 500.0)).color(theme::fg()))
        .child(text(count.to_string()).font(TextStyle::new(12.0, 400.0)).color(theme::faint()))
        .child(spacer())
        .children(adds)
        .children(folds)
}

/// A column that is folded, or has nothing in it: as narrow as its name on its side.
fn strip_view(status: Status, count: usize) -> El {
    let label = status_label(status);
    let (title, glyph) = match status {
        Status::Backlog => (format!("Show the backlog ({count})"), Some(&icons::CHEVRON_RIGHT)),
        Status::Todo => (format!("{label} is empty. New task in {label}"), Some(&icons::PLUS)),
        _ => (format!("{label}: nothing here"), None),
    };
    let name = text(label).font(TextStyle::new(12.5, 500.0)).color(theme::muted());
    let name = row().center().size(18.0, 120.0).child(el().w(120.0).rotate(FRAC_PI_2).child(name));
    let shape = if glyph.is_some() { ui::tap(format!("column/{label}/open"), title.clone()).hover(theme::hover()) } else { row() };
    let body = col()
        .items_center()
        .gap(8.0)
        .pt(12.0)
        .w_full()
        .children(glyph.map(|g| ui::icon(g, 14.0, theme::faint())))
        .child(ui::status_icon(status, 14.0))
        .child(text(count.to_string()).font(TextStyle::new(12.0, 400.0)).color(theme::faint()))
        .child(name);
    let shape = shape.w_full().h_full().items_start().radius(12.0).help(title).child(body);
    match status {
        Status::Backlog => shape.on_press(|s: &mut State| s.prefer(|p| p.backlog = true)),
        Status::Todo => shape.on_press(|s: &mut State, tx: &mut Tx| new_task::open(s, Status::Todo, tx)),
        _ => shape,
    }
}

fn drop_line(status: Status) -> El {
    el().w_full().h(2.0).radius(1.0).fill(theme::status(status))
}

/// What a card in a column stands under and in: its pen, and its level of a stack that is spread.
fn dressed(s: &State, t: &Arc<Task>, stacks: &[Arc<Stack>], labelled: bool, width: f32) -> El {
    let pen = labelled.then(|| pens::label(s, t)).flatten();
    let spread = stacks.iter().find(|st| st.has(t) && !s.prefs.gathers(st));
    let card = card(s, t, width);
    let card = match spread {
        Some(of) => el().w_full().pt(10.0).child(card).child(stack::mark(of, t).pin(Some(1.0), Some(8.0), None, None)),
        None => card,
    };
    col().w_full().children(pen).child(card)
}

fn cards_view(s: &State, seen: &Seen, status: Status, width: f32) -> El {
    let cards: Rc<[Entry]> = seen.entries(status).into();
    let count = cards.len();
    let keys = cards.clone();
    let stacks = seen.stacks.clone();
    let labelled = seen.shows == Shows::All;
    let before = s.kanban.drop.as_ref().filter(|at| at.to == status && s.kanban.stack.is_none()).map(|at| at.before.clone());
    let end = before == Some(None) && s.prefs.sort == Sort::Manual;
    let list = col().key("cards").w_full().growth(rune::el::GrowthSpec::default()).virtual_rows(
        count,
        84.0,
        move |_: &State, i| keys[i].stack.as_ref().map_or_else(|| format!("{}/{}", keys[i].task.host_id, keys[i].task.id), |st| st.key()).into(),
        move |s: &State, i| {
            let Entry { task: t, stack, hidden } = &cards[i];
            let here = before.as_ref().is_some_and(|b| b.as_ref() == Some(&t.id));
            let after = end && i + 1 == count;
            let next = cards.get(i + 1).map(|e| e.task.id.clone());
            let line = |on: bool| on.then(|| drop_line(status));
            let card = match stack {
                Some(of) => stack::card(s, of, *hidden, width - 16.0),
                None => dressed(s, t, &stacks, labelled, width - 16.0),
            };
            let slot = col()
                .w_full()
                .px(8.0)
                .pb(8.0)
                .children(line(here).map(|l| l.key("before").mb(8.0)))
                .child(card)
                .children(line(after).map(|l| l.key("after").mt(8.0)));
            target(slot, status, None, Some((t.id.clone(), next)))
        },
    );
    let nothing = (count == 0).then(|| {
        let said = match status {
            _ if !seen.all.of(status).is_empty() => "No matching tasks",
            Status::InProgress => "Drop a task here to start its agent",
            _ => "No tasks",
        };
        col().key("empty").w_full().px(8.0).children(end.then(|| drop_line(status))).child(dialogs::hint(said))
    });
    let archived = if status == Status::Done { seen.shown.archived.len() } else { 0 };
    let old = (archived > 0).then(|| {
        ui::tap("board/archived", format!("{archived} archived"))
            .w_full()
            .center()
            .gap(6.0)
            .py(6.0)
            .radius(6.0)
            .hover(theme::hover())
            .help("Tasks done for two days or more are in the list view")
            .child(ui::icon(&icons::ARCHIVE, 12.0, theme::faint()))
            .child(text(format!("{archived} archived")).font(TextStyle::new(12.0, 400.0)).color(theme::faint()))
            .on_press(|s: &mut State| s.prefer(|p| (p.view, p.archived) = (View::List, true)))
    });
    ui::scroller(format!("cards/{}", status_label(status)))
        .grow(1.0)
        .pt(4.0)
        .scroll_drag_auto_scroll(DragAutoScroll::new(36.0, 700.0))
        .children((count > 0).then_some(list))
        .children(nothing)
        .children(old)
}

fn card(s: &State, t: &Arc<Task>, width: f32) -> El {
    let who = TaskRef::of(t);
    let open = s.open.as_ref() == Some(&who) || s.kanban.picked.contains(&who);
    let when = said_when(t, s.now);
    let agent = s.agent_of(t);
    let asked = Said::of(s, t);
    let copied = s.copied.as_ref().is_some_and(|(t, _)| *t == who);
    // What says how long something has yet to go says another thing each minute.
    let minute = if t.remind_at.is_some() || t.limit_reset_at.is_some() { s.now / 60_000 } else { 0 };
    let of = (s.boards, s.board.revision, &when, open, theme::look(), width.to_bits(), minute, asked.key(), copied);
    memo(format!("card/{}/{}", t.host_id, t.id), of, || card_view(s, t, &when, agent, &asked, [open, copied], width))
}

/// How long its agent has run, or how long ago anything happened.
pub fn said_when(t: &Task, now: i64) -> String {
    let since = t.run_started_at.as_deref().filter(|_| t.running).and_then(huntaway_client::logic::board::epoch_ms);
    match since {
        Some(since) => duration(now - since),
        None => time_ago(&t.last_activity_at, now),
    }
}

fn card_view(s: &State, t: &Arc<Task>, when: &str, agent: &str, asked: &Said, [open, copied]: [bool; 2], width: f32) -> El {
    let unread = unread_in_review(t);
    let review = theme::status(Status::InReview);
    let (fill, edge) = match t.status {
        Status::NeedsAttention => (theme::panel2(), theme::status(t.status).alpha(0.35)),
        _ if unread => (theme::tint(theme::column(), review, 0.1), review.alpha(0.8)),
        _ if t.review.as_ref().is_some_and(|r| r.state == "running") => (theme::panel2(), review.alpha(0.4)),
        _ => (theme::panel2(), theme::line()),
    };
    let fresh = unread.then(|| ui::dot(8.0, review).role("img").label("New in review").help("New in review: not opened since it came here"));
    let relations = s.relations();
    let wide = badges::is_wide(width - 26.0);
    let at = format!("card/{}/{}", t.host_id, t.id);
    let marks = huntaway_client::logic::badges::badges(&s.board, &relations, t, s.now, &s.zone);
    // What doesn't fit beside the state is cut off, the last first.
    let marks = row().w(0.0).grow(1.0).items_center().gap(8.0).clip_rounded(0.0).children(marks.iter().map(|b| badges::badge(&at, t, b, wide)));
    let top = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(
            row()
                .items_center()
                .gap(4.0)
                .children(fresh)
                .child(ui::icon(icons::agent(agent), 11.0, theme::muted()))
                .child(text(t.key.clone()).font(type_::KEY).color(theme::faint())),
        )
        .child(marks)
        .child(badges::state(s, t, when, wide));
    let wont = t.status == Status::Done && t.resolution.as_deref() == Some("wont_fix");
    let title = text(t.title.clone()).font(type_::BODY).color(if wont { theme::muted() } else { theme::fg() }).w_full().wrap();
    let reason = t.attention_reason.as_ref().filter(|_| t.status == Status::NeedsAttention).map(|why| reason(why, 3));
    let wait = wait_said(t);
    let wait = wait.map(|said| {
        row()
            .w_full()
            .gap(5.0)
            .child(el().pt(3.0).child(ui::icon(&icons::HOURGLASS, 11.0, theme::muted())))
            .child(text(said).font(type_::SMALL).color(theme::muted()).w(0.0).grow(1.0).max_lines(2))
    });
    let body = ui::tap(format!("card/{}/{}", t.host_id, t.id), format!("{} {}", t.key, t.title))
        .items_stretch()
        .w(width)
        .padding(12.0)
        .radius(8.0)
        .fill(if open { theme::raised() } else { fill })
        .border(1.0, if open { theme::accent().alpha(0.6) } else { edge })
        .hover_fill(theme::raised())
        .hover_border(if open { theme::accent().alpha(0.6) } else { theme::line_strong() })
        .child(
            col()
                .grow(1.0)
                .w(0.0)
                .gap(4.0)
                .child(top)
                .child(title)
                .children(reason.map(|e| e.mt(4.0)))
                .children(wait)
                .children((!t.todos.is_empty()).then(|| todos(t, 5).mt(4.0)))
                .children(foot(t, &at, asked, copied).map(|e| e.mt(4.0))),
        );
    let made = relations.progress(t).filter(|p| p.total > 0);
    let bar = made.map(|p| badges::progress(p.done, p.total, width - 2.0).pin(Some(0.0), None, None, Some(0.0)));
    movable(body.clip_rounded(8.0).children(bar), t, width)
}

/// What its agent waits for.
pub fn wait_said(t: &Task) -> Option<String> {
    let w = agent_waiting(t)?;
    let pr = w.pull_request.as_ref().map(|pr| format!("watching #{}", pr.number));
    let said: Vec<String> = w.reason.clone().filter(|r| !r.is_empty()).into_iter().chain(pr).collect();
    (!said.is_empty()).then(|| said.join(" · "))
}

/// Takes `t` among the picked tasks, or out of them.
fn pick(s: &mut State, t: &TaskRef) {
    huntaway_client::logic::query::toggle(&mut s.kanban.picked, t.clone());
}

/// What stands for a task and can be opened, picked, have its menu, and be dragged to a column.
pub fn movable(e: El, t: &Arc<Task>, width: f32) -> El {
    let (opens, menu, ghost) = (TaskRef::of(t), TaskRef::of(t), t.clone());
    e.on_press(move |s: &mut State, tx: &mut Tx| if tx.mods().cmd { pick(s, &opens) } else { s.open_task(opens.clone()) })
        .on_secondary_press(move |s: &mut State, p: PointerPress, tx: &mut Tx| {
            if tx.mods().cmd {
                return pick(s, &menu);
            }
            s.kanban.sub = None;
            s.over = Some(Over::CardMenu(menu.clone(), [p.x, p.y]));
        })
        .drag_payload(TaskRef::of(t))
        .drag_preview(move |_: &State| ghost_of(&ghost, width))
        .drag_preview_opacity(0.92)
        .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| s.kanban.drop = None)
}

/// What is under the pointer while a card is dragged.
fn ghost_of(t: &Task, width: f32) -> El {
    col()
        .w(width)
        .padding(12.0)
        .gap(4.0)
        .radius(8.0)
        .fill(theme::raised())
        .border(1.0, theme::line_strong())
        .shadow(8.0, 24.0, rune::Color::BLACK.alpha(0.4))
        .child(text(t.key.clone()).font(type_::KEY).color(theme::faint()))
        .child(text(t.title.clone()).font(type_::BODY).color(theme::fg()).w_full().wrap())
}

/// Why a task needs a person.
pub fn reason(why: &str, lines: usize) -> El {
    let said = text(why.to_owned()).font(type_::SMALL).color(theme::amber_ink()).w_full();
    let said = if lines == 0 { said.wrap().selectable(true) } else { said.max_lines(lines) };
    col().w_full().px(8.0).py(6.0).radius(6.0).fill(theme::status(Status::NeedsAttention).alpha(0.08)).child(said)
}

/// The agent's todo list, its first `most`.
pub fn todos(t: &Task, most: usize) -> El {
    let more = t.todos.len().saturating_sub(most);
    let lines = t.todos.iter().take(most).map(|todo| {
        let (mark, ink) = match todo.status.as_str() {
            "completed" => ("✓", theme::faint()),
            "in_progress" => ("◐", theme::fg()),
            _ => ("○", theme::muted()),
        };
        let said = text(todo.text.clone()).font(type_::SMALL).color(ink).w(0.0).grow(1.0).truncate();
        let said = if todo.status == "completed" { said.strike(0, todo.text.len(), None) } else { said };
        row().w_full().gap(6.0).child(text(mark).font(type_::SMALL).color(ink).w(10.0)).child(said)
    });
    let more = (more > 0).then(|| text(format!("({more} more item{})", if more == 1 { "" } else { "s" })).font(type_::SMALL).color(theme::faint()));
    col().role("list").label("Todo list").w_full().children(lines).children(more)
}

/// The number a pull request has in its address, as `#12`.
pub fn pr_label(url: &str) -> String {
    url.trim_end_matches('/').rsplit('/').next().filter(|n| n.parse::<u64>().is_ok()).map_or_else(|| "PR".to_owned(), |n| format!("#{n}"))
}

pub fn cost(usd: f64) -> Option<String> {
    (usd > 0.0).then(|| format!("${usd:.2}"))
}

fn foot(t: &Task, at: &str, asked: &Said, copied: bool) -> Option<El> {
    let made = badges::artifacts(at, t, asked, copied);
    let spent = cost(t.cost_usd).map(|c| text(c).font(type_::FAINT).color(theme::faint()));
    (!made.is_empty() || spent.is_some())
        .then(|| row().w_full().items_center().gap(8.0).child(row().w(0.0).grow(1.0).items_center().gap(8.0).clip_rounded(0.0).children(made)).children(spent))
}

/// A line of a bin: a task that can be opened, or dragged out of it.
fn bin_line(at: &str, t: &Arc<Task>, more: Option<El>) -> El {
    let e = ui::tap(format!("{at}/{}/{}", t.host_id, t.id), format!("{} {}", t.key, t.title)).w_full().px(8.0).py(6.0).radius(6.0).hover(theme::hover()).child(
        col().w_full().gap(3.0).children(more).child(
            row()
                .w_full()
                .gap(8.0)
                .child(text(t.key.clone()).font(type_::KEY).color(theme::faint()))
                .child(text(t.title.clone()).font(type_::BODY).color(theme::fg()).w(0.0).grow(1.0).wrap()),
        ),
    );
    // It covers columns that the task may be on its way to.
    movable(e, t, COLUMN - 16.0).on_payload_drag_start(|s: &mut State, _, _: &mut Tx| s.over = None)
}

fn bin_view(key: &str, anchor: &str, name: &str, note: &str, empty: &str, lines: Vec<El>) -> El {
    let none = lines.is_empty().then(|| dialogs::hint(empty));
    ui::popover(key, anchor, Side::Bottom, Align::Start, 290.0)
        .role("dialog")
        .label(name.to_owned())
        .child(
            row()
                .w_full()
                .px(8.0)
                .py(4.0)
                .child(text(name.to_owned()).font(TextStyle::new(12.5, 500.0)).color(theme::fg()))
                .child(spacer())
                .child(text(note.to_owned()).font(type_::FAINT).color(theme::faint())),
        )
        .child(ui::scroller(format!("{key}/list")).max_h(520.0).children(lines))
        .children(none)
}

/// What is ready for merge, under its button.
pub fn queue(s: &State) -> El {
    let seen = Seen::of(s);
    let line = |e: &Entry| match &e.stack {
        Some(of) => el().key(of.key()).w_full().px(4.0).pb(6.0).child(stack::card(s, of, e.hidden, 268.0)),
        None => bin_line("queue", &e.task, None),
    };
    let lines = seen.entries(QUEUE).iter().map(line).collect();
    bin_view("queue", "board/queue", "Ready for merge", "top merges first", "Drop a task here to have its agent merge it", lines)
}

/// The tasks with a reminder, the soonest first.
pub fn reminders(s: &State) -> El {
    let seen = Seen::of(s);
    let line = |t: &Arc<Task>| {
        let at = t.remind_at.as_deref().unwrap_or("");
        let ink = if is_due(Some(at), s.now) { theme::amber() } else { theme::faint() };
        let what = t.reminder.as_ref().filter(|r| !r.is_empty()).map(|r| format!(" · {r}")).unwrap_or_default();
        let when = row().w_full().items_center().gap(5.0).child(ui::icon(&icons::BELL, 11.0, ink));
        bin_line(
            "reminder",
            t,
            Some(when.child(text(format!("{}{what}", s.zone.reminder(at, s.now))).font(type_::FAINT).color(ink).w(0.0).grow(1.0).truncate())),
        )
    };
    let lines = seen.all.reminders(&seen.query).iter().map(line).collect();
    bin_view("reminders", "board/reminders", "Reminders", "soonest first", "Drop a task here to be reminded of it", lines)
}

/// A line of an open menu that has a menu of its own.
pub fn sub_menu(s: &State, label: &str, key: &'static str, glyph: Option<&'static rune::Icon>, items: Vec<MenuItem>) -> MenuItem {
    let items = items.into_iter().map(MenuEntry::item).collect();
    let item = MenuItem::new(label).key(key).submenu(items, s.kanban.sub == Some(key)).submenu_min_width(180.0);
    let item = item.on_submenu(move |s: &mut State, open: bool| {
        if open {
            s.kanban.sub = Some(key);
        } else if s.kanban.sub == Some(key) {
            s.kanban.sub = None;
        }
    });
    match glyph {
        Some(glyph) => menu_icon(item, glyph),
        None => item,
    }
}

/// Where a task can go: a column, or done in one of the ways it can end.
pub fn move_items(t: &TaskRef, task: &Task) -> Vec<MenuItem> {
    let mut all: Vec<MenuItem> = dialogs::places()
        .map(|status| {
            let to = Move::to(t.clone(), status);
            let item = MenuItem::new(status_label(status))
                .key(format!("move/{}", status_label(status)))
                .lead(ui::status_icon(status, 13.0))
                .checked(task.status == status);
            item.on_select_tx(move |s: &mut State, tx: &mut Tx| {
                s.close_over(tx);
                if s.task(&to.task).is_some_and(|t| t.status != to.to) {
                    start(s, to.clone());
                }
            })
        })
        .collect();
    for (how, label) in ENDS {
        let to = Move { resolution: Some(how), ..Move::to(t.clone(), Status::Done) };
        let on = task.status == Status::Done && task.resolution.as_deref().unwrap_or("done") == how;
        let item = MenuItem::new(label).key(format!("end/{how}")).lead(ui::status_icon(Status::Done, 13.0)).checked(on);
        all.push(item.on_select_tx(move |s: &mut State, tx: &mut Tx| {
            s.close_over(tx);
            start(s, to.clone());
        }));
    }
    all
}

/// What can be done with a task, on its card and in its own view.
pub fn card_menu(s: &State, t: &TaskRef, [x, y]: [f32; 2], layer: &mut Vec<El>) {
    let Some(task) = s.task(t) else { return };
    let closes = |s: &mut State, _: &mut Tx| {
        if matches!(s.over, Some(Over::CardMenu(..))) {
            (s.over, s.kanban.sub) = (None, None);
        }
    };
    let patches = |patch: Value| {
        let t = t.clone();
        move |s: &mut State, tx: &mut Tx| {
            s.close_over(tx);
            s.update_task(&t, patch.clone());
        }
    };
    let asks = |ask: Ask| move |s: &mut State, tx: &mut Tx| dialogs::open(s, ask.clone(), tx);
    let from = if task.status == QUEUE { "board/queue".to_owned() } else { format!("card/{}/{}", t.host, t.id) };
    let settled = task.settled_at.is_some();
    let star = MenuItem::new(if task.starred { "Unstar" } else { "Star" }).key("star");
    let settle = MenuItem::new(if settled { "Move back to inbox" } else { "Settle" }).key("settle");
    let mut menu = Menu::new("card-menu")
        .label(format!("{} {}", task.key, task.title))
        .at(x, y)
        .open(true)
        .min_width(210.0)
        .on_close_tx(closes)
        .focus_return(from)
        .group_label(task.key.clone())
        .item(sub_menu(s, "Move to", "move", Some(&icons::ARROW_RIGHT), move_items(t, task)))
        .separator()
        .item(menu_icon(star, &icons::STAR).on_select_tx(patches(json!({ "starred": !task.starred }))))
        .item(sub_menu(s, "Remind me", "remind", Some(dialogs::bell()), dialogs::remind_items(s, t)))
        .item(menu_icon(settle, &icons::INBOX).on_select_tx(patches(json!({ "settled": !settled }))));
    if let Some(n) = crate::compare::count(s, task) {
        let (to, item) = (t.clone(), MenuItem::new(format!("Compare all {n} from its prompt")).key("compare"));
        menu = menu.item(menu_icon(item, &icons::GIT_COMPARE_ARROWS).on_select_tx(move |s: &mut State, _: &mut Tx| crate::compare::open(s, to.clone())));
    }
    let pens = pens::menu_items(s, t);
    if !pens.is_empty() {
        menu = menu.item(sub_menu(s, "Pen", "pen", Some(&icons::FENCE), pens));
    }
    menu = menu.separator().item(menu_icon(MenuItem::new("Set title…").key("title"), &icons::PENCIL).on_select_tx(asks(Ask::Title(t.clone()))));
    let facts = Facts::of(task);
    if task.kind == "task" && !facts.lasting {
        menu = menu.item(menu_icon(MenuItem::new("Move to project…").key("project"), &icons::FOLDER_INPUT).on_select_tx(asks(Ask::Move(t.clone()))));
    }
    // An assistant's thread goes with its profile or project.
    if !facts.assistant {
        let delete = menu_icon(MenuItem::new("Delete…").key("delete").danger(true), &icons::TRASH_2);
        menu = menu.separator().item(delete.on_select_tx(asks(Ask::Delete(t.clone()))));
    }
    menu.build_overlay(&ui::kit(), layer);
}

fn named(task: &Task) -> String {
    format!("{} {}", task.key, task.title)
}

/// The buttons of a question. A key that is pressed as it comes up answers with `first`: whether to go on.
fn asks(key: &str, go: &str, first: bool, act: impl Fn(&mut State) + 'static) -> El {
    let focus = |button: El, on: bool| if on { button.autofocus() } else { button };
    let cancel = ui::button(format!("{key}/cancel"), "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over);
    let go = ui::button(format!("{key}/go"), go, Kind::Primary, Look::default()).on_press(move |s: &mut State| act(s));
    row().w_full().justify_end().gap(8.0).child(focus(cancel, !first)).child(focus(go, first))
}

/// Asks whether to move a task whose agent has todos left.
pub fn held(s: &State, m: &Move) -> Option<El> {
    let task = s.task(&m.task)?;
    let left = held_todos(task, m.to);
    let one = left.len() == 1;
    let these = if one { "This item isn't".to_owned() } else { format!("These {} items aren't", left.len()) };
    let ends = if one { "it, or drop it from its list if it no longer applies" } else { "them, or drop them from its list if they no longer apply" };
    let items = left.iter().map(|t| {
        let (mark, ink) = if t.status == "in_progress" { ("◐", theme::fg()) } else { ("○", theme::muted()) };
        row()
            .w_full()
            .gap(8.0)
            .child(text(mark).font(type_::BODY).color(ink))
            .child(text(t.text.clone()).font(type_::BODY).color(theme::fg()).w(0.0).grow(1.0).wrap())
    });
    let body = vec![
        ui::prose(format!("{} stays In progress until its agent's todo list is complete. {these} done:", named(task))),
        col().w_full().gap(4.0).children(items),
        ui::prose(format!("Its agent can finish {ends}. You can move it to {} anyway.", status_label(m.to))),
    ];
    let to = Move { anyway: true, ..m.clone() };
    Some(ui::dialog("held", "The todo list isn't complete", 448.0, body, asks("held", "Move anyway", true, move |s| start(s, to.clone())), State::close_over))
}

/// What going on without `t`'s merge means for those that merge into it or land after it: a paragraph for each.
fn waiting_on(s: &State, t: &Task) -> (Vec<String>, Vec<String>) {
    let relations = s.relations();
    let into = relations.reaching(&t.host_id, &t.id);
    let after: Vec<Arc<Task>> = relations.open_levels(t).into_iter().cloned().collect();
    let base = details::base_of(s, t, "its base branch");
    let base = t.base_branch.as_ref().filter(|b| !b.is_empty()).unwrap_or(&base);
    let (mut waits, mut goes) = (Vec::new(), Vec::new());
    for (tasks, [one, many], stacked) in [(into, ["merges into", "merge into"], false), (after, ["lands after", "land after"], true)] {
        let (keys, single) = (key_list(&tasks), tasks.len() == 1);
        let how = if single { one } else { many };
        let (merge, go) = if single { ("its merge waits", "it goes") } else { ("their merges wait", "they go") };
        if tasks.is_empty() {
            continue;
        }
        waits.push(format!("{keys} {how} it: {merge}, and you'll be asked where {go} now (where it was going, one of them in its place, or closed too)."));
        goes.push(if stacked {
            let them = if single { "it" } else { "them" };
            format!("{keys} {how} it: the board restacks {them} onto {base} as if it were merged, without its commits.")
        } else {
            format!("{keys} {how} it: {} into {base} instead.", if single { "it merges" } else { "they merge" })
        });
    }
    (waits, goes)
}

/// Asks whether to call a task done whose branch isn't merged. It comes by itself, once the host has said so, so a key
/// meant for something else mustn't say yes.
pub fn unmerged(s: &State, m: &Move) -> Option<El> {
    let task = s.task(&m.task)?;
    let to = m.clone();
    let done = move |s: &mut State| {
        s.over = None;
        go(s, &to);
    };
    let (waits, goes) = waiting_on(s, task);
    let warn = |all: Vec<String>| all.into_iter().map(|said| text(said).font(type_::BODY).color(theme::amber_ink()).w_full().wrap());
    if let Some(how) = m.resolution.filter(|r| *r != "done") {
        let label = resolution_label(how).to_lowercase();
        let body = std::iter::once(ui::prose(format!("{} is closed without being merged.", named(task)))).chain(warn(waits)).collect();
        let (title, go) = (format!("Complete as {label}?"), format!("Complete as {label}"));
        return Some(ui::dialog("unmerged", &title, 448.0, body, asks("unmerged", &go, false, done), State::close_over));
    }
    let base = task.base_branch.clone().or_else(|| s.project_of(task)?.base_branch.clone()).unwrap_or_else(|| "its base branch".into());
    let pr = task.pr_url.as_ref().map_or_else(String::new, |url| format!(" (its pull request {} isn't merged)", pr_label(url)));
    let said = format!(
        "{} has work that isn't merged into {base}{pr}. Moving it to Done doesn't merge it: Ready for merge has its agent do that. Its branch and worktree are kept.",
        named(task)
    );
    let body = std::iter::once(ui::prose(said)).chain(warn(goes)).collect();
    Some(ui::dialog("unmerged", "Move to Done without merging?", 448.0, body, asks("unmerged", "Move to Done", false, done), State::close_over))
}
