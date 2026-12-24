//! An open task (apps/web/src/components/task/TaskView.tsx): its header, its tabs and what matters of it beside them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use huntaway_client::logic::board::background_idle;
use huntaway_client::logic::details::{Facts, opening_tab};
use huntaway_client::logic::inbox::Only;
use huntaway_client::logic::kanban::{Scope, can_run_agents};
use huntaway_client::logic::query::{Kind as Label, dependency_queued, labels};
use huntaway_client::logic::review as rules;
use huntaway_client::logic::sidebar::profile_of;
use huntaway_client::logic::time::is_due;
use huntaway_client::model::{Project, Status, Task};
use rune::tok::TextStyle;
use rune::{Color, Cx, El, TextEdit, Tx, col, el, row, spacer, text};
use rune_kit::Menu;
use serde_json::{Value, json};

use crate::action::{self, Action};
use crate::learn::{self, Whose};
use crate::page::{Page, Stands};
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{
    agents, background, brief, browser, changes, code, composer, context, desk, details, dialogs, document, flows, icons, log, memory, review, routines,
    terminal, thread,
};

/// How wide a task is shown at most, and from which width on it has the column of what matters.
const WIDE: f32 = 1400.0;
const WITH_ITEMS: f32 = 880.0;
const ITEMS: f32 = 320.0;
/// From which width on its tabs and buttons are in one line with its title.
const ONE_LINE: f32 = 1060.0;
const EDGE: f32 = 32.0;

/// A part of a task's view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tab {
    /// What its agent made to be read, by its label.
    Document(Label),
    /// The guide of the subject it teaches.
    Guide,
    Thread,
    /// What there is to know of that subject, where it doesn't stand beside the thread.
    Objectives,
    Changes,
    Code,
    /// What an assistant writes each morning.
    Brief,
    Memory,
    /// What an assistant does by itself.
    Routines,
    Review,
    /// What the steps of a workflow write, by the tab's name.
    Flow(String),
    /// What the approval rules asked about.
    Actions,
    Terminal,
    /// A tool of the host's in a terminal of its own, by its id.
    Tool(String),
    Details,
}

impl Tab {
    fn name(&self) -> &str {
        match self {
            Self::Document(label) => label.label(),
            Self::Guide => "Guide",
            Self::Thread => "Thread",
            Self::Objectives => "Objectives",
            Self::Changes => "Changes",
            Self::Code => "Code",
            Self::Brief => "Brief",
            Self::Memory => "Memory",
            Self::Routines => "Routines",
            Self::Review => "Review",
            Self::Flow(name) | Self::Tool(name) => name,
            Self::Actions => "Actions",
            Self::Terminal => "Terminal",
            Self::Details => "Details",
        }
    }

    fn key(&self) -> String {
        match self {
            Self::Flow(name) => format!("task/tab/flow/{name}"),
            _ => format!("task/tab/{}", self.name().to_lowercase()),
        }
    }

    /// Whether the column of what matters stands beside it.
    fn has_column(&self) -> bool {
        !matches!(
            self,
            Self::Document(_) | Self::Guide | Self::Objectives | Self::Brief | Self::Memory | Self::Changes | Self::Code | Self::Terminal | Self::Tool(_)
        )
    }
}

/// What stands beside a task in place of what matters of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aside {
    Browser,
    Desktop,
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
    /// The tab that was picked for the open task; the one it opened on without it.
    pub tab: Option<Tab>,
    /// The tab it opened on: it stays as the task moves on.
    opened: Option<Tab>,
    pub document: document::Ui,
    pub brief: brief::Ui,
    pub routines: routines::Ui,
    pub aside: Option<Aside>,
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
    /// What was folded or unfolded, by its key.
    pub toggled: HashSet<String>,
    /// Which of its background's buttons was pressed last, by its key.
    pub doing: Option<String>,
    /// A server that was shared.
    pub shared: Option<Shared>,
}

/// A server of the open task that was shared with tailcat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shared {
    pub port: u16,
    /// What reaches it from any computer.
    pub command: String,
    pub here: Here,
}

/// Whether a shared server is reached on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Here {
    Not,
    Starting,
    At(String),
    Failed(String),
}

impl Ui {
    pub fn of(&self, t: &TaskRef, name: &'static str) -> Option<&Action> {
        self.acts.get(&(t.clone(), name))
    }

    pub fn toggle(&mut self, at: &str) {
        if !self.toggled.remove(at) {
            self.toggled.insert(at.to_owned());
        }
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
    let card = if s.over.is_some() || ui::covered() { card } else { card.modal_tx(true, State::leave_task) };
    ui::over("task/over").center().child(card)
}

/// The parts of `task`, in the web board's order, with or without the column of what matters beside them. A thread of one, such as a reviewer's, is only that.
fn tabs(s: &State, task: &Task, column: bool) -> Vec<Tab> {
    if review::kind(task).is_some() {
        return vec![Tab::Thread];
    }
    let Facts { assistant, code, .. } = Facts::of(task);
    // A project's assistant has neither a brief nor routines.
    let own = assistant && task.assistant_project_id.is_none();
    let code = code && task.task_type.as_deref() != Some("routine");
    let flows = flows::runs(s, &TaskRef::of(task), task);
    let flows = flows.iter().flat_map(|runs| runs.tabs()).map(|name| Tab::Flow(name.to_owned()));
    let documents = labels(task).into_iter().filter(|_| task.document_at.is_some()).map(Tab::Document);
    let learns = learn::subject::is_shown(s, task);
    learns
        .then_some(Tab::Guide)
        .into_iter()
        .chain(documents)
        .chain([Tab::Thread])
        .chain((learns && !column).then_some(Tab::Objectives))
        .chain([Tab::Changes, Tab::Code].into_iter().filter(|_| code))
        .chain(own.then_some(Tab::Brief))
        .chain(assistant.then_some(Tab::Memory))
        .chain(own.then_some(Tab::Routines))
        .chain(rules::has_tab(task, s.project_of(task)).then_some(Tab::Review))
        .chain(flows)
        .chain(assistant.then_some(Tab::Actions))
        .chain([Tab::Terminal, Tab::Details])
        .collect()
}

/// The tab that `task` opens on, as it is now.
fn first(task: &Task) -> Tab {
    match opening_tab(task) {
        "details" => Tab::Details,
        "thread" => Tab::Thread,
        // The first of them is the one whose document is there to be read.
        _ => labels(task).first().map_or(Tab::Thread, |label| Tab::Document(*label)),
    }
}

/// Notes which tab the open task opened on, once the task is known.
pub fn follow(s: &mut State) {
    if s.task.opened.is_none() {
        s.task.opened = s.open.as_ref().and_then(|t| s.task(t)).map(|task| first(task));
    }
}

/// The tab that is shown of `task`: its thread in place of one that isn't there.
pub fn shown(s: &State, task: &Task) -> Tab {
    let tab = s.task.tab.clone().or_else(|| learn::guide::is_open(s).then_some(Tab::Guide));
    let tab = tab.or_else(|| s.task.opened.clone()).unwrap_or_else(|| first(task));
    let there = match &tab {
        Tab::Tool(id) => terminal::is_open(s, &TaskRef::of(task), id),
        tab => *tab == Tab::Thread || tabs(s, task, false).contains(tab),
    };
    if there { tab } else { Tab::Thread }
}

/// The task in `width` points.
pub fn panel(s: &State, t: &TaskRef, width: f32, cx: &mut Cx<State>) -> El {
    let shell = col().h_full().fill(theme::bg());
    let Some(task) = s.task(t).map(|task| s.whole(task)) else {
        let said = if s.board.loaded && s.sought(t).refused().is_some() {
            ui::prose("This task isn't on the board any more.").w(280.0)
        } else {
            ui::spinner(22.0, theme::accent())
        };
        let close = ui::icon_button("task/close", "Close (Esc)", &icons::X, 28.0).on_press(State::close_task);
        let close = (s.stands() != Some(Stands::Whole)).then_some(close);
        return shell.child(row().w_full().h(48.0).padding(10.0).justify_end().children(close)).child(col().w_full().grow(1.0).center().child(said));
    };
    let mut tab = shown(s, &task);
    if tab == Tab::Objectives && s.task.aside.is_none() && width >= WITH_ITEMS {
        tab = Tab::Thread;
    }
    let of = review::kind(&task);
    let with = s.task.aside.filter(|_| of.is_none());
    let column = with.is_none() && width >= WITH_ITEMS && tab.has_column() && (of.is_none() || review::parent(s, &task).is_some());
    let share = match with {
        Some(Aside::Browser) => browser::share(s),
        _ => 0.5,
    };
    let room = if column {
        width - ITEMS - 1.0
    } else if with.is_some() {
        (width * (1.0 - share)).round()
    } else {
        width
    };
    let whole = |key: &str, e: El| col().key(key.to_owned()).w(room).grow(1.0).min_h(0.0).child(e);
    let body = match &tab {
        Tab::Thread => thread::view(s, t, &task, room, cx),
        Tab::Document(label) => whole(&tab.key(), document::tab(s, t, &task, *label, room)),
        Tab::Guide => whole("guide", learn::subject::guide(s, &task, room, cx)),
        Tab::Objectives => whole("objectives", learn::subject::beside(s, &task, room)),
        Tab::Changes => whole("changed", changes::tab(s, t, &task, room)),
        Tab::Code => whole("read", code::tab(s, t, room)),
        Tab::Brief => whole("brief", brief::tab(s, t, &task, room)),
        Tab::Memory => memory::tab(s, t, &task, room),
        Tab::Routines => whole("routines", routines::tab(s, &task)),
        Tab::Review => whole("reviewed", review::tab(s, t, &task, room)),
        Tab::Flow(name) => whole(&tab.key(), flows::tab(s, t, &task, name, room)),
        Tab::Terminal => whole("terminal", terminal::tab(s, t, &task, None, room)),
        Tab::Tool(id) => whole(&format!("terminal/{id}"), terminal::tab(s, t, &task, Some(id), room)),
        Tab::Actions => whole("logged", log::tab(s, t, &task, room)),
        Tab::Details => whole("details", details::tab(s, t, &task, room, column)),
    };
    let talks = tab == Tab::Thread;
    let held = talks.then(|| details::held_bar(s, t, &task, room)).flatten();
    let summary = (talks && of.is_none()).then(|| review::summary_bar(s, t, &task, room)).flatten();
    let behind = talks.then(|| background::banner(s, t, &task)).flatten();
    let talk = col().key("talk").w(room).h_full().children(held).child(body).children(summary).children(behind);
    // A terminal takes what is typed itself.
    let talk = if matches!(tab, Tab::Terminal | Tab::Tool(_)) { talk } else { talk.child(composer::view(s, t, &task)) };
    let aside = column.then(|| {
        let beside = match of {
            Some(_) => review::aside(s, &task, ITEMS).unwrap_or_else(col),
            None if learn::subject::is_shown(s, &task) => learn::subject::beside(s, &task, ITEMS),
            None if tab == Tab::Details => details::side(s, t, &task, ITEMS),
            None => details::key_items(s, t, &task, ITEMS),
        };
        row().key("aside").h_full().child(el().w(1.0).h_full().fill(theme::line())).child(beside)
    });
    let beside = with.map(|with| match with {
        Aside::Browser => browser::view(s),
        Aside::Desktop => desk::view(s, t),
    });
    // In a narrow window it takes the thread's place.
    let (talk, beside) = match beside {
        None => (Some(talk), None),
        Some(it) if width < WITH_ITEMS => (None, Some(col().key("with").w(width).h_full().child(it))),
        Some(it) => {
            let split = (with == Some(Aside::Browser)).then(|| browser::splitter(s, width));
            (Some(talk), Some(row().key("with").w(width - room).h_full().children(split).child(col().grow(1.0).min_w(0.0).h_full().child(it))))
        }
    };
    s.requests.drawn.set(tab == Tab::Thread && talk.is_some() && agents::viewed(s, t).is_none());
    let refused = s.task.refused.as_ref().map(|why| ui::error_bar("task/refused", why, |s| s.task.refused = None));
    let head = shell.children(header(s, t, &task, &tab, width)).child(ui::line().key("task/line")).children(refused);
    head.child(row().key("task/body").w_full().grow(1.0).min_h(0.0).children(talk).children(beside).children(aside))
}

/// The tabs, the shown one on a ground of its own.
fn strip(s: &State, task: &Task, tab: &Tab, column: bool) -> El {
    let one = |t: Tab| {
        let on = t == *tab;
        let mark = match &t {
            Tab::Guide => Some(ui::icon(&icons::BOOK_OPEN, 11.0, if on { theme::fg() } else { theme::muted() })),
            Tab::Document(label) => Some(ui::icon(document::icon(*label), 11.0, if on { theme::fg() } else { theme::muted() })),
            Tab::Review => review::dot(s, task).map(|ink| ui::dot(6.0, ink)),
            Tab::Flow(_) => Some(ui::icon(&icons::WORKFLOW, 11.0, if on { theme::fg() } else { theme::muted() }).help("A workflow's tab")),
            _ => None,
        };
        let name = text(t.name().to_owned()).font(type_::SMALL).color(if on { theme::fg() } else { theme::muted() });
        ui::tap(t.key(), t.name().to_owned())
            .role("tab")
            .a11y_selected(on)
            .h(24.0)
            .px(9.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .gap(5.0)
            .children(mark)
            .child(name)
            .on_press(move |s: &mut State| match &t {
                Tab::Terminal => terminal::show(s, Tab::Terminal),
                Tab::Guide => learn::guide::show(s),
                t => s.task.tab = Some(t.clone()),
            })
    };
    row().key("task/tabs").role("tablist").label("Task").items_center().gap(2.0).children(tabs(s, task, column).into_iter().map(one))
}

/// Where the task is, what there is to know of that, and the page it stands for: its project, its group or its profile.
struct From {
    name: String,
    help: String,
    glyph: Option<&'static rune::Icon>,
    to: To,
}

#[derive(Clone)]
enum To {
    Board(Scope),
    Page(Page),
    /// The inbox, narrowed to where the task is.
    Inbox(String, Only),
}

fn place(s: &State, task: &Task) -> Option<From> {
    let project = s.project_of(task);
    let profile = profile_of(&s.board, &task.host_id, &task.profile_id);
    let facts = Facts::of(task);
    let board = |p: &Project| Scope::Project { host: p.host_id.clone(), id: p.id.clone() };
    let of_profile = |name: &str| Scope::Profile(name.to_owned());
    let from = |name: String, help: &str, to: Scope| From { name, help: help.to_owned(), glyph: None, to: To::Board(to) };
    if let Some(id) = &task.assistant_project_id {
        let own = s.project(&task.host_id, id)?;
        let help = format!("{}'s own assistant: back to its board", own.name);
        return Some(from(own.name.clone(), &help, board(own)));
    }
    if facts.assistant {
        return profile.map(|name| from(name.to_owned(), "The profile's assistant: in no project, and off the board", of_profile(name)));
    }
    if task.task_type.as_deref() == Some("routine") {
        let to = To::Page(Page::Assistant(profile?.to_owned()));
        let help = "A routine's run of the profile's assistant: back to the assistant".to_owned();
        return Some(From { name: format!("{}'s assistant", profile?), help, glyph: None, to });
    }
    if task.learning_subject_id.is_some() {
        let (whose, of, name) = match project {
            Some(p) => (Whose::Project { host: p.host_id.clone(), id: p.id.clone() }, "project", p.name.clone()),
            None => (Whose::Profile(profile?.to_owned()), "profile", profile?.to_owned()),
        };
        let help = format!("A learning subject's thread: back to the {of}'s Learn page");
        return Some(From { name, help, glyph: Some(&icons::GRADUATION_CAP), to: To::Page(whose.page()) });
    }
    let mut found = if let Some(name) = task.group_name.clone().filter(|_| facts.group) {
        let scope = Scope::Group { host: task.host_id.clone(), name: name.clone() };
        From { glyph: Some(&icons::FOLDER), ..from(name, "A group task: it plans the work of the group's projects", scope) }
    } else if let Some(p) = project {
        from(p.name.clone(), "", board(p))
    } else {
        from(profile?.to_owned(), "A scratch task: in no project, on its profile's board", of_profile(profile?))
    };
    if let Some(name) = profile.filter(|_| s.prefs.threads && !facts.group) {
        found.to = To::Inbox(name.to_owned(), project.map_or(Only::Scratch, |p| Only::Project(p.host_id.clone(), p.id.clone())));
    }
    Some(found)
}

fn go(s: &mut State, to: &To) {
    match to {
        To::Page(page) => s.visit(page.clone()),
        To::Inbox(profile, only) => crate::projects::only(s, profile, Some(only.clone())),
        // Over a board the task stays open, on the board it is of.
        To::Board(scope) => s.show(scope.clone()),
    }
}

fn header(s: &State, t: &TaskRef, task: &Arc<Task>, tab: &Tab, width: f32) -> Vec<El> {
    let of = review::kind(task);
    let place = place(s, task).map(|from| {
        let name = ui::tap("task/place", from.name.clone())
            .gap(4.0)
            .hover_brightness(1.4)
            .children(from.glyph.map(|glyph| ui::icon(glyph, 12.0, theme::muted())))
            .child(text(from.name).font(type_::NAV).color(theme::muted()).max_w(180.0).truncate());
        let name = if from.help.is_empty() { name } else { name.help(from.help) };
        let name = name.on_press(move |s: &mut State| go(s, &from.to));
        row().key("project").items_center().gap(8.0).child(name).child(ui::icon(&icons::CHEVRON_RIGHT, 13.0, theme::faint()))
    });
    // A reviewer's thread is found by the task it reviews.
    let from = review::parent(s, task).filter(|_| of.is_some()).map(|parent| {
        let to = TaskRef::of(&parent);
        let back = ui::tap("task/back", format!("Back to {}", parent.key))
            .gap(6.0)
            .hover_brightness(1.4)
            .help(format!("Back to {} {}", parent.key, parent.title))
            .child(ui::icon(&icons::CHEVRON_LEFT, 14.0, theme::muted()))
            .child(text(parent.key.clone()).font(TextStyle::new(12.0, 400.0).mono()).color(theme::muted()))
            .on_press(move |s: &mut State| s.open_task(to.clone()));
        row().key("of").items_center().gap(8.0).child(back).child(ui::icon(&icons::CHEVRON_RIGHT, 13.0, theme::faint()))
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
    let title = if of.is_some() {
        text(review::title(s, task)).key("task/name").role("heading").font(TextStyle::new(13.5, 500.0)).color(theme::fg()).shrink().truncate()
    } else if s.task.renames == Some(Renames::Header) {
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
    // A page isn't closed, and beside an assistant there is no board to be beside.
    let closes = s.stands() != Some(Stands::Whole);
    let sizes = closes && s.page == Page::Board;
    let one_line = width >= ONE_LINE;
    let column = s.task.aside.is_none() && width >= WITH_ITEMS && tab.has_column();
    let controls = |s: &State, t: &TaskRef, task: &Arc<Task>, tab: &Tab| -> Vec<El> {
        (!column).then(|| agents::pill(s, t)).flatten().into_iter().chain(controls(s, t, task, tab, width >= WITH_ITEMS && s.task.aside.is_none())).collect()
    };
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
        .children(from)
        .child(ui::icon(icons::agent(s.agent_of(task)), 13.0, theme::muted()))
        .children(of.is_none().then(|| text(task.key.clone()).font(TextStyle::new(12.0, 400.0).mono()).color(theme::faint()).selectable(true)))
        .children(scratch)
        .child(title)
        .children(pin)
        .children(of.is_none().then_some(star))
        .child(spacer().key("space"))
        .children(more)
        .children(sizes.then(|| ui::icon_button("task/size", size, glyph, 28.0).on_press(|s: &mut State| s.beside = !s.beside)))
        .children(closes.then(|| ui::icon_button("task/close", "Close (Esc)", &icons::X, 28.0).on_press(State::close_task)));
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

/// What can be done with the task, and its tabs: `column` where what matters can stand beside them.
fn controls(s: &State, t: &TaskRef, task: &Arc<Task>, tab: &Tab, column: bool) -> Vec<El> {
    let full = context::pill(s, t, task);
    if review::kind(task).is_some() {
        return full.into_iter().chain(run_button(s, t, task)).collect();
    }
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
            .on_press(move |s: &mut State| crate::inbox::settle(s, &who, !on))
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
    let profile = profile_of(&s.board, &task.host_id, &task.profile_id).filter(|_| facts.assistant && task.assistant_project_id.is_none());
    let runs_on = profile.and_then(|name| crate::page::host_picker(s, name));
    runs_on
        .into_iter()
        .chain(settles)
        .chain([bell])
        .chain(full)
        .chain([strip(s, task, tab, column)])
        .chain(terminal::buttons(s, t, tab))
        .chain([browser::button(s)])
        .chain(desk::button(s, task))
        .chain(run_button(s, t, task))
        .collect()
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
    let flows = flows::runs(s, t, task).is_some_and(|runs| runs.running());
    if task.running || reviewing || flows {
        let idle = background_idle(task);
        let help = match (idle, task.running) {
            (true, _) => "Stop the agent's run, and the background work it left going with it. The agent is told what stopped with your next message.",
            (_, true) => "Stop the agent. It keeps what it has done, and carries on with your next message.",
            _ => "Stop the review, the summaries and the task's workflows",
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
    let can = review::kind(task).is_none() && s.host(&t.host).is_some_and(can_run_agents) && task.session_id.is_none() && task.status != Status::Done;
    (can && !facts.lasting && task.task_type.as_deref() != Some("routine"))
        .then(|| acts("task/start", "Start", Kind::Primary, &icons::PLAY, "tasks.send", json!({ "id": t.id, "text": "" })))
}
