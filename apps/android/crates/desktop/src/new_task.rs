//! The New task dialog: a project, what to do, a title if the person has one, and whether to start now. The web board's
//! has far more (agent, model, attachments, dependencies): apps/web/src/components/layout/NewTaskModal.tsx.

use std::rc::Rc;

use huntaway_client::logic::board::{project_key, projects_of, status_label};
use huntaway_client::logic::kanban::{Scope, can_run_agents};
use huntaway_client::model::{Project, Status};
use rune::tok::TextStyle;
use rune::{El, Key, KeyEvent, TextEdit, Tx, col, row, spacer, text};
use serde_json::json;

use crate::composer;
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};

/// What is written for a new task.
#[derive(Default)]
pub struct Ui {
    /// The picked project's `<host id>/<project id>`.
    project: Option<String>,
    title: TextEdit,
    pub description: TextEdit,
    status: Status,
    later: bool,
    /// Its task is being made, by the call this stands for. What was sent isn't written on meanwhile.
    making: Option<Rc<()>>,
    pub error: Option<String>,
    /// It was refused where nobody saw it: the next opening has it as it was.
    refused: bool,
    /// Those whose dialog was closed before their task was made, while another is written.
    aside: Vec<Self>,
}

impl Ui {
    pub fn busy(&self) -> bool {
        self.making.is_some()
    }

    fn is_made_by(&self, call: &Rc<()>) -> bool {
        self.making.as_ref().is_some_and(|making| Rc::ptr_eq(making, call))
    }
}

const DESCRIPTION: &str = "new/description";

pub fn open(s: &mut State, status: Status, tx: &mut Tx) {
    begin(s, status);
    tx.focus_when_shown(DESCRIPTION, false);
}

/// Opens the dialog empty, on the project the board shows or the only one there is, or with what was refused since it
/// was closed. What is still being made is put aside: it is another task's.
pub fn begin(s: &mut State, status: Status) {
    s.over = Some(Over::NewTask);
    let mut last = std::mem::take(&mut s.new_task);
    let mut aside = std::mem::take(&mut last.aside);
    if last.busy() || last.refused {
        aside.push(last);
    }
    if let Some(at) = aside.iter().position(|n| n.refused) {
        s.new_task = Ui { refused: false, ..aside.remove(at) };
        s.new_task.aside = aside;
        return;
    }
    let mine = projects_of(&s.board.profiles, &s.board.projects, s.profile());
    let project = match s.scope() {
        Some(Scope::Project { host, id }) => Some(format!("{host}/{id}")),
        _ => {
            if let [only] = mine[..] {
                Some(project_key(only))
            } else {
                None
            }
        }
    };
    s.new_task = Ui { project, status, later: status == Status::Backlog, aside, ..Ui::default() };
}

fn ready(s: &State) -> bool {
    let n = &s.new_task;
    n.project.is_some() && !(n.title.text.trim().is_empty() && n.description.text.trim().is_empty())
}

fn picked(s: &State) -> Option<&Project> {
    s.board.projects.iter().find(|p| Some(project_key(p)) == s.new_task.project)
}

/// Whether the picked project's host runs agents. One that doesn't would make the task and then refuse to start it.
fn agents(s: &State) -> bool {
    picked(s).is_none_or(|p| s.host(&p.host_id).is_some_and(can_run_agents))
}

fn create(s: &mut State, _: &mut Tx) {
    if s.new_task.busy() || !ready(s) {
        return;
    }
    let project = picked(s).map(|p| (p.host_id.clone(), p.id.clone()));
    let (Some((host, project)), Some(client)) = (project, &s.client) else { return };
    let n = &s.new_task;
    let mut task = json!({ "project_id": project, "description": n.description.text.trim(), "status": n.status });
    if !n.title.text.trim().is_empty() {
        task["title"] = n.title.text.trim().into();
    }
    if !n.later && agents(s) {
        task["start"] = true.into();
    }
    let pending = client.call(&host, "tasks.create", json!({ "task": task }));
    let call = Rc::new(());
    s.new_task.making = Some(call.clone());
    s.new_task.error = None;
    s.when(pending, move |s, answer, tx| {
        let shown = s.over == Some(Over::NewTask) && s.new_task.is_made_by(&call);
        match answer {
            // It goes to the new task only from the dialog that made it, not from wherever the person has gone since.
            Ok(made) => {
                s.new_task.aside.retain(|n| !n.is_made_by(&call));
                if s.new_task.is_made_by(&call) {
                    s.new_task.making = None;
                }
                if shown && let Some(id) = made["id"].as_str() {
                    tx.blur();
                    s.open_task(TaskRef { host, id: id.to_owned() });
                }
            }
            Err(why) => {
                if !shown {
                    s.kanban.error = Some(format!("The new task wasn't made: {}", why.text));
                }
                let n = &mut s.new_task;
                if let Some(n) = if n.is_made_by(&call) { Some(n) } else { n.aside.iter_mut().find(|n| n.is_made_by(&call)) } {
                    (n.making, n.refused, n.error) = (None, !shown, Some(why.text));
                }
            }
        }
    });
}

fn chip(p: &Project, on: bool) -> El {
    let key = project_key(p);
    ui::tap(format!("new/project/{key}"), &p.name)
        .a11y_selected(on)
        .h(28.0)
        .px(10.0)
        .radius(6.0)
        .fill(if on { theme::accent().alpha(0.18) } else { theme::panel2() })
        .border(1.0, if on { theme::accent().alpha(0.7) } else { theme::line() })
        .hover(theme::hover())
        .child(text(p.name.clone()).font(type_::BUTTON).color(if on { theme::fg() } else { theme::muted() }))
        .on_press(move |s: &mut State| s.new_task.project = Some(key.clone()))
}

pub fn view(s: &State) -> El {
    let n = &s.new_task;
    let mine = projects_of(&s.board.profiles, &s.board.projects, s.profile());
    let projects = (mine.len() > 1).then(|| {
        let chips = mine.iter().map(|p| chip(p, n.project.as_ref() == Some(&project_key(p))));
        row().key("new/projects").role("group").label("Project").w_full().flex_wrap().gap(6.0).children(chips)
    });
    let said = "What should the agent do?";
    let description = ui::input(DESCRIPTION, said, said, &n.description).min_h(120.0).read_only(n.busy()).on_edit(|s: &mut State| &mut s.new_task.description);
    let title = ui::input("new/title", "Title", "Title (optional: the board writes one)", &n.title)
        .single_line()
        .read_only(n.busy())
        .on_edit(|s: &mut State| &mut s.new_task.title)
        .on_submit(create);
    let runs = agents(s);
    let start = runs.then(|| {
        ui::tap("new/start", "Start its agent now")
            .role("switch")
            .a11y_selected(!n.later)
            .gap(8.0)
            .h(28.0)
            .child(
                row()
                    .center()
                    .size(16.0, 16.0)
                    .radius(4.0)
                    .fill(if n.later { theme::panel2() } else { theme::accent_strong() })
                    .border(1.0, if n.later { theme::line_strong() } else { theme::accent_strong() })
                    .children((!n.later).then(|| ui::icon(&crate::icons::CHECK, 12.0, rune::Color::WHITE))),
            )
            .child(text("Start its agent now").font(type_::BODY).color(theme::fg()))
            .on_press(|s: &mut State| s.new_task.later = !s.new_task.later)
    });
    let fields = col()
        .key("fields")
        .w_full()
        .gap(10.0)
        .on_key_preview(|s: &mut State, k: &KeyEvent, tx: &mut Tx| {
            let submits = k.key == Key::Enter && k.mods.cmd;
            if submits {
                create(s, tx);
            }
            submits
        })
        .children(projects)
        .child(composer::growing(description, 8.0, 320.0).key("description").w_full())
        .child(title)
        .child(text(format!("It goes in {}.", status_label(n.status))).font(TextStyle::new(12.0, 400.0)).color(theme::faint()))
        .children(n.error.as_ref().map(|why| ui::error_text(why).key("new/error")));
    let look = Look { busy: n.busy(), disabled: !ready(s), ..Look::default() };
    let footer = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .children(start)
        .child(spacer().key("space"))
        .child(ui::button("new/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over))
        .child(ui::button("new/create", if n.later || !runs { "Create" } else { "Create and start" }, Kind::Primary, look).help("Ctrl+Enter").on_press(create));
    ui::dialog("new-task", "New task", 600.0, vec![fields], footer, State::close_over)
}
