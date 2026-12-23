//! The profile's tasks by status, one project's or every one's, with a search and the way to a new one.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use huntaway_client::logic::board::{AgentState, FOLDED, agent_note, ago, group_tasks, project_key, projects_of, search_tasks, status_label, unread_in_review};
use huntaway_client::model::{Project, Status, Task};
use rune::{Autocapitalize, Color, Cx, El, InputMode, Selector, TextEdit, Tx, col, memo, row, text};

use crate::icons::{self, Icon};
use crate::screens::new_task;
use crate::state::{Screen, Sheet, State, TaskRef};
use crate::theme::{self, space, status_color, type_};
use crate::ui::{self, Mark};

const FAB: f32 = 56.0;

#[derive(Default)]
pub struct Ui {
    pub text: TextEdit,
    pub searching: bool,
    /// The statuses turned from how they begin: Backlog and Done folded, the rest open.
    turned: HashSet<Status>,
    rows: Selector<Vec<Row>>,
    names: Selector<Names>,
}

/// Projects' names by `(host id, project id)`.
pub type Names = HashMap<(String, String), String>;

enum Row {
    Head(Status, usize, bool),
    Task(Arc<Task>),
    Empty,
}

pub fn open_task(s: &mut State, task: &TaskRef) {
    s.open(Screen::Task(task.clone()));
}

/// Every project's name.
pub fn project_names(s: &State) -> Rc<Names> {
    s.tasks.names.get_or_compute(s.board.revision, || s.board.projects.iter().map(|p| ((p.host_id.clone(), p.id.clone()), p.name.clone())).collect())
}

/// The shown profile's projects.
pub fn projects(s: &State) -> Vec<&Project> {
    projects_of(&s.board.profiles, &s.board.projects, s.profile())
}

/// The picked project, while the shown profile has it.
pub fn picked(s: &State) -> Option<&Project> {
    let picked = s.picked_project.as_ref()?;
    projects(s).into_iter().find(|p| project_key(p) == *picked)
}

fn folded(s: &State, status: Status) -> bool {
    FOLDED.contains(&status) != s.tasks.turned.contains(&status)
}

fn rows(s: &State) -> Rc<Vec<Row>> {
    let text = s.tasks.text.text.as_str();
    let folds: Vec<bool> = huntaway_client::logic::board::STATUS_ORDER.iter().map(|&st| folded(s, st)).collect();
    s.tasks.rows.get_or_compute((s.board.revision, s.board.loaded, s.profile(), &s.picked_project, text, folds), || {
        let shown = match picked(s) {
            Some(project) => vec![project],
            None => projects(s),
        };
        let shown: HashSet<(&str, &str)> = shown.into_iter().map(|p| (p.host_id.as_str(), p.id.as_str())).collect();
        let of = |t: &&Arc<Task>| t.project_id.as_deref().is_some_and(|p| shown.contains(&(t.host_id.as_str(), p)));
        let listed: Vec<Arc<Task>> = s.board.tasks.values().filter(of).cloned().collect();
        let mut rows = Vec::new();
        for group in group_tasks(&search_tasks(listed, text)) {
            let open = !folded(s, group.status) || !text.trim().is_empty();
            rows.push(Row::Head(group.status, group.tasks.len(), open));
            if open {
                rows.extend(group.tasks.into_iter().map(Row::Task));
            }
        }
        if rows.is_empty() {
            rows.push(Row::Empty);
        }
        rows
    })
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let count = rows(s).len();
    let list = ui::rows(
        "tasks",
        count,
        FAB + space::LG * 2.5,
        |s, i| match rows(s).get(i) {
            Some(Row::Head(status, ..)) => format!("fold/{}", status_label(*status)).into(),
            Some(Row::Task(t)) => format!("task/{}/{}", t.host_id, t.id).into(),
            Some(Row::Empty) | None => "tasks/empty".into(),
        },
        |s, i| match rows(s).get(i) {
            Some(&Row::Head(status, count, open)) => {
                let label = status_label(status);
                ui::section(format!("fold/{label}"), label, Some(status_color(status)), Some(count), Some(open)).on_press(move |s: &mut State| {
                    if !s.tasks.turned.remove(&status) {
                        s.tasks.turned.insert(status);
                    }
                })
            }
            Some(Row::Task(t)) => {
                let named = picked(s).is_none();
                let key = format!("task/{}/{}", t.host_id, t.id);
                memo(&key, (s.board.revision, s.now, named), || {
                    let names = project_names(s);
                    let project = t.project_id.as_ref().filter(|_| named).and_then(|p| names.get(&(t.host_id.clone(), p.clone())));
                    task_card(&key, t, project.map(String::as_str), s.now)
                })
            }
            Some(Row::Empty) => empty(s),
            None => col(),
        },
    );
    let add = (!projects(s).is_empty()).then(|| {
        ui::tap("tasks/new", "New task")
            .pin(None, None, Some(space::LG), Some(space::LG))
            .size(FAB, FAB)
            .radius(FAB / 2.0)
            .center()
            .fill(theme::accent_strong())
            .shadow(4.0, 12.0, Color::srgb(0).alpha(0.4))
            .child(ui::icon(icons::ADD, 30.0, theme::fg()))
            .on_press(|s: &mut State, tx: &mut Tx| new_task::open(s, tx))
    });
    col().w_full().h_full().child(bar(s)).child(list).children(add)
}

fn empty(s: &State) -> El {
    if !s.board.loaded {
        ui::empty("Loading the board…", None, None)
    } else if !s.tasks.text.text.trim().is_empty() {
        ui::empty("No task matches.", None, Some(icons::SEARCH_OUTLINE))
    } else if projects(s).is_empty() {
        ui::empty("No projects in this profile.", Some("Add one on the board, on a computer."), Some(icons::FOLDER_OPEN_OUTLINE))
    } else {
        ui::empty("No tasks yet.", Some("Tap + to give an agent something to do."), Some(icons::CHECKMARK_DONE_OUTLINE))
    }
}

/// The project picker, and the search over the list.
fn bar(s: &State) -> El {
    let name = picked(s).map_or("All projects", |p| p.name.as_str());
    let glyph = if picked(s).is_some() { icons::FOLDER_OUTLINE } else { icons::ALBUMS_OUTLINE };
    let picker = ui::tap("tasks/project", format!("Project: {name}"))
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h(44.0)
        .px(space::MD)
        .gap(space::SM)
        .radius(theme::radius::MD)
        .fill(theme::panel2())
        .border(1.0, theme::line())
        .child(ui::icon(glyph, 17.0, theme::muted()))
        .child(text(name.to_owned()).font(type_::TITLE).color(theme::fg()).grow(1.0).truncate())
        .child(ui::icon(icons::CHEVRON_DOWN, 15.0, theme::faint()))
        .on_press(|s: &mut State| s.sheet = Some(Sheet::Project));
    let (label, glyph) = if s.tasks.searching { ("Close the search", icons::CLOSE) } else { ("Search tasks", icons::SEARCH) };
    let search = ui::icon_button("tasks/search", label, glyph, theme::muted()).on_press(|s: &mut State, tx: &mut Tx| {
        s.tasks.searching = !s.tasks.searching;
        s.tasks.text = TextEdit::default();
        if s.tasks.searching {
            tx.focus("tasks/text", false);
        } else {
            tx.blur();
        }
    });
    let field = s.tasks.searching.then(|| {
        ui::input("tasks/text", "Search tasks", "Search by key or title", &s.tasks.text)
            .single_line()
            .input_mode(InputMode::Search)
            .autocapitalize(Autocapitalize::None)
            .autocorrect(false)
            .on_edit(|s: &mut State| &mut s.tasks.text)
            .on_submit(|_: &mut State, tx| tx.blur())
    });
    col().w_full().px(space::MD).pb(space::SM).gap(space::SM).child(row().w_full().gap(space::SM).items_center().child(picker).child(search)).children(field)
}

/// A task as every list shows it. `key` is its element's; `project` its project's name, where the list has several.
pub fn task_card(key: &str, t: &Task, project: Option<&str>, now: i64) -> El {
    let fresh = unread_in_review(t);
    let reason = t.attention_reason.as_deref().filter(|_| t.status == Status::NeedsAttention);
    let mut pills = Vec::new();
    if let Some((state, label)) = agent_note(t) {
        let ink = match state {
            AgentState::Working => theme::blue(),
            AgentState::Waiting | AgentState::Idle => theme::muted(),
            AgentState::Queued => theme::faint(),
        };
        pills.push(ui::pill(&label, ink, if state == AgentState::Working { Mark::Busy } else { Mark::Icon(icons::TIME_OUTLINE) }));
    }
    let mut mark = |label: &str, ink: Color, glyph: Icon| pills.push(ui::pill(label, ink, Mark::Icon(glyph)));
    if fresh {
        mark("New in review", status_color(Status::InReview), icons::EYE_OUTLINE);
    }
    match t.pr_checks.as_ref().map(|c| c.outcome.as_str()) {
        Some("failed") => mark("Checks failed", theme::red(), icons::CLOSE_CIRCLE_OUTLINE),
        Some("pending") => mark("Checks running", theme::muted(), icons::ELLIPSE_OUTLINE),
        _ => {}
    }
    let head = row()
        .w_full()
        .items_center()
        .gap(space::SM)
        .child(ui::dot(status_color(t.status)))
        .child(text(project.map_or_else(|| t.key.clone(), |p| format!("{} · {p}", t.key))).font(type_::FAINT).color(theme::faint()).grow(1.0).truncate())
        .child(text(ago(&t.last_activity_at, now)).font(type_::FAINT).color(theme::faint()));
    let task = TaskRef { host: t.host_id.clone(), id: t.id.clone() };
    ui::card()
        .key(key.to_owned())
        .role("link")
        .label(format!("{} {}", t.key, t.title))
        .focusable(true)
        .press_fill(theme::panel2())
        .border(1.0, if fresh { status_color(Status::InReview) } else { theme::line() })
        .child(head)
        .child(text(t.title.clone()).font(type_::TITLE).color(theme::fg()).w_full().wrap().max_lines(2))
        .children(reason.map(|r| text(r.to_owned()).font(type_::MUTED).color(theme::amber()).w_full().wrap().max_lines(2)))
        .children((!pills.is_empty()).then(|| row().w_full().flex_wrap().gap(6.0).pt(2.0).children(pills)))
        .on_press(move |s: &mut State| open_task(s, &task))
}

pub fn project_sheet(s: &State, cx: &Cx<State>) -> El {
    const GOING: [Status; 4] = [Status::NeedsAttention, Status::InProgress, Status::InReview, Status::ReadyForMerge];
    let picked = picked(s).map(project_key);
    let lead = |glyph: Icon| Some(ui::icon(glyph, 20.0, theme::muted()));
    let pick = |to: Option<String>| {
        move |s: &mut State| {
            s.picked_project = to.clone();
            s.sheet = None;
        }
    };
    let all = ui::sheet_row("project/all", "All projects", None, lead(icons::ALBUMS_OUTLINE), picked.is_none(), false).on_press(pick(None));
    let rows = projects(s).into_iter().map(|p| {
        let of = |t: &&Arc<Task>| t.host_id == p.host_id && t.project_id.as_ref() == Some(&p.id) && t.kind == "task" && GOING.contains(&t.status);
        let going = match s.board.tasks.values().filter(of).count() {
            0 => "nothing going on".to_owned(),
            n => format!("{n} going on"),
        };
        let host = s.board.hosts.iter().find(|h| h.id == p.host_id && s.board.hosts.len() > 1).map(|h| h.name.as_str());
        let detail = [Some(p.key.as_str()), host, Some(&going)].into_iter().flatten().filter(|d| !d.is_empty()).collect::<Vec<_>>().join(" · ");
        let key = project_key(p);
        let selected = picked.as_ref() == Some(&key);
        ui::sheet_row(format!("project/{key}"), &p.name, Some(&detail), lead(icons::FOLDER_OUTLINE), selected, false).on_press(pick(Some(key)))
    });
    ui::sheet("Project", ui::sheet_insets(cx), col().gap(2.0).child(all).children(rows), None, State::close_sheet)
}
