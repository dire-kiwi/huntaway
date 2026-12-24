//! What a task, a pen or a stack is asked about in a dialog: a title, a reminder, whether to delete it, where to move it
//! (apps/web/src/components/layout/TitleModal.tsx and MoveTaskModal.tsx, components/task/Reminders.tsx).

use std::sync::Arc;

use huntaway_client::logic::kanban::COLUMNS;
use huntaway_client::logic::message::{Attached, split_attachments};
use huntaway_client::logic::query::{is_merged, labels};
use huntaway_client::model::{Project, Status, Task};
use rune::tok::TextStyle;
use rune::{Align, El, Side, TextEdit, Tx, col, edit_access, row, text};
use rune_kit::MenuItem;
use serde_json::{Value, json};

use crate::action::{self, Action};
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, pens, stack};

const NOTE: usize = 500;

/// What is asked.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Title(TaskRef),
    Reminder(TaskRef),
    Delete(TaskRef),
    /// Whether to remove its worktree.
    Teardown(TaskRef),
    /// Which project it goes to.
    Move(TaskRef),
    /// The name of a new pen, and the tasks that go in it.
    NewPen(Vec<TaskRef>),
    /// Another name for the pen of this key.
    PenName(String),
    DeletePen(String),
    /// A stack's title and description, by its key.
    Stack(String),
    /// The name of a new group for some projects of a host, or another one for the group it `was`.
    Group {
        host: String,
        was: Option<String>,
        projects: Vec<String>,
    },
    /// Whether to throw away the comments for a task's agent.
    Comments(TaskRef),
}

impl Ask {
    pub fn task(&self) -> Option<&TaskRef> {
        match self {
            Self::Title(t) | Self::Reminder(t) | Self::Delete(t) | Self::Teardown(t) | Self::Move(t) | Self::Comments(t) => Some(t),
            _ => None,
        }
    }
}

/// What is written in the open one.
#[derive(Default)]
pub struct Ui {
    pub first: TextEdit,
    pub second: TextEdit,
    pub on: bool,
    pub also: bool,
    /// The picked project, as `<host id>/<project id>`.
    pub project: Option<String>,
    /// The copy that was made of a task before its original could be deleted.
    pub made: Option<(TaskRef, String)>,
    pub action: Action,
}

/// The fields a dialog starts with.
fn filled(s: &State, ask: &Ask) -> Ui {
    let field = |said: &str| TextEdit::new(said);
    let task = ask.task().and_then(|t| s.task(t));
    let mut ui = Ui::default();
    match ask {
        Ask::Title(_) => ui.first = field(task.map_or("", |t| &t.title)),
        Ask::Reminder(_) => {
            let at = task.and_then(|t| t.remind_at.as_deref()).and_then(huntaway_client::logic::board::epoch_ms);
            ui.first = field(&s.zone.to_field(at.unwrap_or(s.now + 60 * 60_000)));
            ui.second = field(task.and_then(|t| t.reminder.as_deref()).unwrap_or(""));
        }
        Ask::PenName(key) => ui.first = field(&pens::tab(s, key).map_or_else(String::new, |t| t.name)),
        Ask::Stack(key) => {
            if let Some(of) = stack::by_key(s, key) {
                ui.first = field(of.title());
                ui.second = field(of.bottom().stack_description.as_deref().unwrap_or(""));
            }
        }
        Ask::Group { was, .. } => ui.first = field(was.as_deref().unwrap_or("")),
        Ask::Delete(_) | Ask::Teardown(_) | Ask::Move(_) | Ask::NewPen(_) | Ask::DeletePen(_) | Ask::Comments(_) => {}
    }
    ui
}

pub fn open(s: &mut State, ask: Ask, tx: &mut Tx) {
    begin(s, ask);
    tx.focus_when_shown(FIRST, true);
}

pub fn begin(s: &mut State, ask: Ask) {
    s.kanban.sub = None;
    s.asked = filled(s, &ask);
    s.over = Some(Over::Ask(ask));
}

const FIRST: &str = "ask/first";
const SECOND: &str = "ask/second";

/// Closes the dialog that asked `ask`, if nothing else was opened since.
fn done(s: &mut State, ask: &Ask) {
    if matches!(&s.over, Some(Over::Ask(open)) if open == ask) {
        s.over = None;
    }
}

/// Sends what was asked for and closes the dialog once the board has taken it.
fn send(s: &mut State, ask: Ask, host: &str, method: &str, payload: Value) {
    if !s.asked.action.busy() {
        action::run(
            s,
            host,
            method,
            payload,
            |s| &mut s.asked.action,
            move |s, answer, _| {
                if answer.is_some() {
                    done(s, &ask);
                }
            },
        );
    }
}

fn save_title(s: &mut State, t: &TaskRef) {
    let said = s.asked.first.text.trim().to_owned();
    if said.is_empty() {
        return;
    }
    let ask = Ask::Title(t.clone());
    if s.task(t).is_some_and(|t| t.title == said) {
        done(s, &ask)
    } else {
        send(s, ask, &t.host, "tasks.update", json!({ "id": t.id, "patch": { "title": said } }))
    }
}

fn save_reminder(s: &mut State, t: &TaskRef) {
    let Some(at) = s.zone.iso_of_field(&s.asked.first.text) else { return };
    let what: String = s.asked.second.text.trim().chars().take(NOTE).collect();
    let what = if what.is_empty() { Value::Null } else { what.into() };
    send(s, Ask::Reminder(t.clone()), &t.host, "tasks.update", json!({ "id": t.id, "patch": { "remind_at": at, "reminder": what } }));
}

fn delete(s: &mut State, t: &TaskRef) {
    if s.asked.action.busy() {
        return;
    }
    let branch = s.asked.on;
    let (ask, gone) = (Ask::Delete(t.clone()), t.clone());
    let payload = json!({ "id": t.id, "delete_branch": branch });
    let Some(client) = s.client.clone() else { return };
    let answer = client.call(&t.host, "tasks.delete", payload);
    s.asked.action.begin();
    s.when(answer, move |s, answer, _| {
        // One that is gone already is deleted too.
        let why = answer.err().filter(|why| why.tag != "NotFound").map(|why| why.text);
        let deleted = why.is_none();
        s.asked.action.end(why);
        if deleted {
            done(s, &ask);
            crate::inbox::leave(s, &gone);
        }
    });
}

/// The projects `t` can go to.
fn others<'a>(s: &'a State, t: &Task) -> Vec<&'a Project> {
    let own = |p: &Project| p.host_id == t.host_id && Some(&p.id) == t.project_id.as_ref();
    s.board.projects.iter().filter(|p| !own(p)).collect()
}

fn project_key(p: &Project) -> String {
    format!("{}/{}", p.host_id, p.id)
}

fn picked<'a>(s: &'a State, t: &Task) -> Option<&'a Project> {
    let all = others(s, t);
    all.iter().find(|p| Some(project_key(p)) == s.asked.project).or(all.first()).copied()
}

/// Makes the copy in the other project, then deletes the original if asked.
fn move_task(s: &mut State, t: &TaskRef, delete_original: bool) {
    let Some(task) = s.task(t).cloned() else { return };
    if s.asked.action.busy() {
        return;
    }
    if let Some((copy, _)) = s.asked.made.clone() {
        return finish_move(s, t, &copy, delete_original);
    }
    let Some(to) = picked(s, &task).cloned() else { return };
    let labels: Vec<_> = task.labels.iter().filter(|_| !labels(&task).is_empty()).cloned().collect();
    let mut new = json!({ "project_id": to.id, "title": task.title, "status": if task.status == Status::Backlog { "backlog" } else { "todo" } });
    if !task.description.is_empty() {
        new["description"] = task.description.clone().into();
    }
    if !labels.is_empty() {
        new["labels"] = labels.into();
    }
    if task.task_type.as_deref() == Some("scratch") {
        new["task_type"] = "scratch".into();
    }
    let from = t.clone();
    let files = split_attachments(&task.description).1;
    if to.host_id == t.host || files.is_empty() {
        make_copy(s, &from, &to.host_id, new, delete_original);
    } else {
        let files = files.into_iter().rev().collect();
        carry(s, Carry { from, to: to.host_id, new, delete_original, files, said: task.description.clone() });
    }
}

/// Attachments on their way to another host, one after another.
struct Carry {
    from: TaskRef,
    to: String,
    new: Value,
    delete_original: bool,
    /// Those that are left, the next one last.
    files: Vec<Attached>,
    /// The description, with the paths of those that are there.
    said: String,
}

fn carry(s: &mut State, mut c: Carry) {
    let Some(next) = c.files.pop() else {
        c.new["description"] = c.said.into();
        return make_copy(s, &c.from, &c.to, c.new, c.delete_original);
    };
    let ask = json!({ "id": next.id, "name": next.name });
    let host = c.from.host.clone();
    action::run(
        s,
        &host,
        "attachments.get",
        ask,
        |s| &mut s.asked.action,
        move |s, answer, _| {
            let Some(file) = answer else { return };
            let to = c.to.clone();
            let payload = json!({ "name": file["name"], "data": file["data"] });
            action::run(
                s,
                &to,
                "attachments.upload",
                payload,
                |s| &mut s.asked.action,
                move |s, answer, _| {
                    let Some(new) = answer.as_ref().and_then(|a| a["path"].as_str()) else { return };
                    c.said = c.said.replace(&next.path, new);
                    carry(s, c);
                },
            );
        },
    );
}

fn make_copy(s: &mut State, from: &TaskRef, host: &str, new: Value, delete_original: bool) {
    let (from, to) = (from.clone(), host.to_owned());
    action::run(
        s,
        host,
        "tasks.create",
        json!({ "task": new }),
        |s| &mut s.asked.action,
        move |s, answer, _| {
            let Some(id) = answer.as_ref().and_then(|a| a["id"].as_str()) else { return };
            let key = answer.as_ref().and_then(|a| a["key"].as_str()).unwrap_or("the copy").to_owned();
            let copy = TaskRef { host: to, id: id.to_owned() };
            s.asked.made = Some((copy.clone(), key));
            finish_move(s, &from, &copy, delete_original);
        },
    );
}

fn finish_move(s: &mut State, from: &TaskRef, copy: &TaskRef, delete_original: bool) {
    let (ask, copy) = (Ask::Move(from.clone()), copy.clone());
    let goes = move |s: &mut State| {
        done(s, &ask);
        s.open_task(copy.clone());
    };
    if !delete_original {
        return goes(s);
    }
    let Some(client) = s.client.clone() else { return };
    let answer = client.call(&from.host, "tasks.delete", json!({ "id": from.id }));
    s.asked.action.begin();
    s.when(answer, move |s, answer, _| {
        let why = answer.err().filter(|why| why.tag != "NotFound").map(|why| why.text);
        let gone = why.is_none();
        s.asked.action.end(why);
        if gone {
            goes(s);
        }
    });
}

fn field(second: bool, label: &str, placeholder: &str, edit: &TextEdit) -> El {
    let shape = ui::input(if second { SECOND } else { FIRST }, label, placeholder, edit);
    if second { shape.on_edit(edit_access(|s: &mut State| &mut s.asked.second)) } else { shape.on_edit(edit_access(|s: &mut State| &mut s.asked.first)) }
}

/// The buttons under a dialog: a way out, and what it is for.
fn buttons(s: &State, go: &str, kind: Kind, off: bool, act: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let look = Look { busy: s.asked.action.busy(), disabled: off, ..Look::default() };
    row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(ui::button("ask/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over))
        .child(ui::button("ask/go", go, kind, look).on_press(act))
}

fn small(what: impl Into<String>) -> El {
    text(what.into()).font(type_::SMALL).color(theme::faint()).w_full().wrap()
}

pub fn view(s: &State, ask: &Ask) -> Option<El> {
    let err = s.asked.action.error.as_ref();
    let said = |mut body: Vec<El>, lead: &str| {
        body.extend(err.map(|why| ui::error_text(&format!("{lead}{why}")).key("ask/error")));
        body
    };
    let first = &s.asked.first;
    let empty = first.text.trim().is_empty();
    let task = ask.task().and_then(|t| s.task(t));
    Some(match ask {
        Ask::Title(t) => {
            let (go, enter) = (t.clone(), t.clone());
            let name = field(false, "Title", "What the task is called", first).single_line().on_submit(move |s: &mut State, _: &mut Tx| save_title(s, &enter));
            let body = vec![name, small("A title set by hand stays as it is, rather than following your messages.")];
            let foot = buttons(s, "Save", Kind::Primary, empty, move |s, _| save_title(s, &go));
            ui::dialog("ask", &format!("The title of {}", task?.key), 448.0, said(body, "Couldn't change the title: "), foot, State::close_over)
        }
        Ask::Reminder(t) => {
            let (go, enter) = (t.clone(), t.clone());
            let good = s.zone.iso_of_field(&first.text).is_some();
            let when = field(false, "When", "2026-01-31 09:00", first).single_line().on_submit(move |s: &mut State, _: &mut Tx| save_reminder(s, &enter));
            let what = field(true, "What for", "What for (optional)", &s.asked.second).min_h(64.0);
            let bad = (!good && !empty).then(|| ui::error_text("Write the day and the time as 2026-01-31 09:00.").key("ask/bad"));
            let body = vec![small(task?.title.clone()), when, what].into_iter().chain(bad).collect();
            let foot = buttons(s, "Remind me", Kind::Primary, !good, move |s, _| save_reminder(s, &go));
            ui::dialog("ask", "Remind me", 448.0, said(body, "Couldn't set the reminder: "), foot, State::close_over)
        }
        Ask::Delete(t) => {
            let go = t.clone();
            let body = said(delete_body(s, task?), "Couldn't delete the task: ");
            let foot = buttons(s, "Delete task", Kind::Danger, false, move |s, _| delete(s, &go));
            ui::dialog("ask", &format!("Delete {}?", task?.key), 448.0, body, foot, State::close_over)
        }
        Ask::Teardown(t) => {
            let (go, on, also) = (t.clone(), s.asked.on, s.asked.also);
            let branch = task?.branch.as_deref().unwrap_or("it was on");
            let what = format!(
                "Runs the project's teardown script, then removes the worktree directory. The branch {branch} is kept unless you delete it, so the agent \
                 can pick up where it left off later."
            );
            let body = vec![
                ui::prose(what),
                ui::check_box("ask/force", "Discard uncommitted changes", on).on_press(move |s: &mut State| s.asked.on = !on),
                ui::check_box("ask/branch", "Also delete the branch", also).on_press(move |s: &mut State| s.asked.also = !also),
            ];
            let foot = buttons(s, "Tear down", Kind::Danger, false, move |s, _| {
                let payload = json!({ "id": go.id, "force": s.asked.on, "delete_branch": s.asked.also });
                send(s, Ask::Teardown(go.clone()), &go.host, "git.teardownWorktree", payload);
            });
            ui::dialog("ask", "Tear down worktree", 512.0, said(body, "Couldn't tear it down: "), foot, State::close_over)
        }
        Ask::Move(t) => move_view(s, t, task?),
        Ask::NewPen(tasks) => {
            let title = match tasks.len() {
                0 => "New pen".to_owned(),
                1 => "Put the task in a new pen".to_owned(),
                n => format!("Put {n} tasks in a new pen"),
            };
            pen_name(s, ask, &title, "Create pen", said)
        }
        Ask::PenName(key) => pen_name(s, ask, &format!("Rename the {} pen", pens::tab(s, key)?.name), "Rename", said),
        Ask::DeletePen(key) => {
            let tab = pens::tab(s, key)?;
            let tasks = pens::count(s, &tab);
            let mut what = if tasks > 0 { "Its tasks aren't deleted: they stay on the board, in no pen." } else { "It has no tasks." }.to_owned();
            if tab.pens.iter().any(|p| p.thread_id.is_some()) {
                what += " Its own thread is deleted with it.";
            }
            let (title, key) = (format!("Delete the {} pen?", tab.name), key.clone());
            let foot = buttons(s, "Delete pen", Kind::Danger, false, move |s, _| {
                s.over = None;
                pens::delete(s, &key);
            });
            ui::dialog("ask", &title, 448.0, vec![ui::prose(what)], foot, State::close_over)
        }
        Ask::Group { host, was, projects } => {
            let title = match (was, projects.first().and_then(|id| s.project(host, id))) {
                (Some(was), _) => format!("Rename {was}"),
                (None, Some(p)) => format!("New group for {}", p.name),
                (None, None) => return None,
            };
            let save = {
                let (host, was, projects) = (host.clone(), was.clone(), projects.clone());
                move |s: &mut State| crate::projects::name_group(s, &host, was.as_deref(), &projects)
            };
            let enter = save.clone();
            let name = field(false, "Group name", "Group name", first).single_line().on_submit(move |s: &mut State, _: &mut Tx| enter(s));
            let foot = buttons(s, "Save", Kind::Primary, empty, move |s, _| save(s));
            ui::dialog("ask", &title, 448.0, said(vec![name], ""), foot, State::close_over)
        }
        Ask::Comments(t) => {
            let t = t.clone();
            let foot = buttons(s, "Discard", Kind::Danger, false, move |s, _| crate::changes::discard(s, &t));
            let what = "Throw away all the comments for the agent that haven't been sent?".to_owned();
            ui::dialog("ask", "Discard the comments", 448.0, vec![ui::prose(what)], foot, State::close_over)
        }
        Ask::Stack(key) => {
            let of = stack::by_key(s, key)?;
            let note = if of.bottom().stack_pinned {
                "Set by hand: they stay as they are as levels come and go, until a model writes them again."
            } else {
                "A model writes them from the levels' titles and descriptions as the stack changes. Set by hand, they stay as they are."
            };
            let bottom = TaskRef::of(of.bottom());
            let (again, ask_again) = (bottom.clone(), ask.clone());
            let save = {
                let ask = ask.clone();
                move |s: &mut State| {
                    let (title, about) = (s.asked.first.text.trim().to_owned(), s.asked.second.text.trim().to_owned());
                    if !title.is_empty() {
                        let payload = json!({ "id": bottom.id, "title": title, "description": about });
                        send(s, ask.clone(), &bottom.host, "tasks.updateStack", payload);
                    }
                }
            };
            let enter = save.clone();
            let title = field(false, "Title", "Title", first).single_line().on_submit(move |s: &mut State, _: &mut Tx| enter(s));
            let about = field(true, "Description", "What the whole stack is for", &s.asked.second).min_h(88.0);
            let rewrite = ui::button("ask/again", "Write them again", Kind::Ghost, Look { disabled: s.asked.action.busy(), ..Look::default() });
            let rewrite = rewrite.on_press(move |s: &mut State| {
                send(s, ask_again.clone(), &again.host, "tasks.updateStack", json!({ "id": again.id, "regenerate": true }));
            });
            let foot = row().w_full().child(rewrite).child(buttons(s, "Save", Kind::Primary, empty, move |s, _| save(s)).w(0.0).grow(1.0));
            let body = said(vec![title, about, small(note)], "Couldn't change the stack: ");
            ui::dialog("ask", "The stack's title and description", 512.0, body, foot, State::close_over)
        }
    })
}

fn pen_name(s: &State, ask: &Ask, title: &str, go: &str, said: impl Fn(Vec<El>, &str) -> Vec<El>) -> El {
    let save = {
        let ask = ask.clone();
        move |s: &mut State| {
            let name = s.asked.first.text.trim().to_owned();
            if name.is_empty() {
                return;
            }
            s.over = None;
            match &ask {
                Ask::NewPen(tasks) if tasks.is_empty() => pens::create(s, &name),
                Ask::NewPen(tasks) => pens::put(s, tasks, Some(&name)),
                Ask::PenName(key) => pens::rename(s, key, &name),
                _ => {}
            }
        }
    };
    let enter = save.clone();
    let name = field(false, "Pen name", "Today, Parked, Billing rework…", &s.asked.first).single_line().on_submit(move |s: &mut State, _: &mut Tx| enter(s));
    let body = vec![name, small("A pen holds tasks from any of the profile's projects, and shows as a tab on its board.")];
    let foot = buttons(s, go, Kind::Primary, s.asked.first.text.trim().is_empty(), move |s, _| save(s));
    ui::dialog("ask", title, 448.0, said(body, ""), foot, State::close_over)
}

/// What deleting `t` does, to it and to those that hang on it.
fn delete_body(s: &State, t: &Arc<Task>) -> Vec<El> {
    let relations = s.relations();
    let mut body = vec![ui::prose("This stops any running agent, deletes the thread, and removes its worktree, discarding any uncommitted changes.")];
    let mut warn = |hang: Vec<&Arc<Task>>, one: &str, many: &str| {
        let keys = hang.iter().map(|t| t.key.as_str()).collect::<Vec<_>>().join(", ");
        let (how, then) = if hang.len() == 1 {
            (one, "its merge waits, and you'll be asked where it goes now")
        } else {
            (many, "their merges wait, and you'll be asked where they go now")
        };
        if !hang.is_empty() {
            body.push(text(format!("{keys} {how} it: {then}.")).font(type_::BODY).color(theme::amber_ink()).w_full().wrap());
        }
    };
    warn(relations.incoming(t).iter().filter(|i| i.status != Status::Done).collect(), "merges into", "merge into");
    warn(if is_merged(t) { Vec::new() } else { relations.open_levels(t) }, "lands after", "land after");
    if let Some(branch) = &t.branch {
        let on = s.asked.on;
        body.push(ui::check_box("ask/branch", &format!("Also delete branch {branch}"), on).on_press(move |s: &mut State| s.asked.on = !on));
    }
    body
}

fn move_view(s: &State, t: &TaskRef, task: &Task) -> El {
    let made = s.asked.made.as_ref().map(|(_, key)| key.clone());
    let all = others(s, task);
    let title = format!("Move {} to another project", task.key);
    if all.is_empty() {
        let close = ui::button("ask/cancel", "Close", Kind::Ghost, Look::default()).on_press(State::close_over);
        return ui::dialog(
            "ask",
            &title,
            512.0,
            vec![ui::prose("There's no other project to move it to.")],
            row().w_full().justify_end().child(close),
            State::close_over,
        );
    }
    let named = all.iter().any(|p| p.host_id != task.host_id || p.profile_id != task.profile_id);
    let to = picked(s, task).map(project_key);
    let line = |p: &&Project| {
        let profile = s.board.profiles.iter().find(|f| named && f.host_id == p.host_id && f.id == p.profile_id);
        let label = profile.map_or_else(|| p.name.clone(), |f| format!("{} ({})", p.name, f.name));
        let key = project_key(p);
        let on = to.as_ref() == Some(&key);
        let shape = ui::check_line(format!("ask/to/{key}"), &label, on, Some(crate::sidebar::key_chip(p))).role("radio");
        shape.disabled(made.is_some() || s.asked.action.busy()).on_press(move |s: &mut State| s.asked.project = Some(key.clone()))
    };
    let list = ui::scroller("ask/projects").max_h(220.0).radius(8.0).border(1.0, theme::line()).padding(4.0).children(all.iter().map(line));
    let column = if task.status == Status::Backlog { "Backlog" } else { "To do" };
    let mut body = vec![
        list,
        ui::prose(format!(
            "A new task is made there with this one's title, prompt and labels, in {column}, with its agent not started. Its thread, branch and worktree stay with this one."
        )),
        ui::prose("Delete the original to move it, or keep it to have both. Deleting it stops any running agent and removes its worktree."),
    ];
    if let Some(why) = &s.asked.action.error {
        let said = made.as_ref().map_or_else(|| format!("Couldn't move the task: {why}"), |m| format!("Made {m}, but couldn't delete {}: {why}", task.key));
        body.push(ui::error_text(&said).key("ask/error"));
    }
    let (keep, gone) = (t.clone(), t.clone());
    let look = Look { busy: s.asked.action.busy(), ..Look::default() };
    let (keeps, deletes) = match made {
        Some(_) => (format!("Keep {}", task.key), format!("Delete {}", task.key)),
        None => ("Keep original".to_owned(), "Delete original".to_owned()),
    };
    let foot = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(ui::button("ask/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over))
        .child(ui::button("ask/keep", &keeps, Kind::Secondary, look).on_press(move |s: &mut State| move_task(s, &keep, false)))
        .child(ui::button("ask/go", &deletes, Kind::Danger, look).on_press(move |s: &mut State| move_task(s, &gone, true)));
    ui::dialog("ask", &title, 512.0, body, foot, State::close_over)
}

/// When to be reminded of a task, for a menu.
pub fn remind_items(s: &State, t: &TaskRef) -> Vec<MenuItem> {
    let set = |t: &TaskRef, at: Value| {
        let t = t.clone();
        move |s: &mut State, tx: &mut Tx| {
            s.close_over(tx);
            let patch = if at.is_null() { json!({ "remind_at": null, "reminder": null }) } else { json!({ "remind_at": at }) };
            s.update_task(&t, patch);
        }
    };
    let iso = huntaway_client::logic::board::iso;
    let mut all: Vec<MenuItem> =
        s.zone.presets(s.now).into_iter().map(|(label, at)| MenuItem::new(label).key(format!("remind/{label}")).on_select_tx(set(t, iso(at).into()))).collect();
    let to = t.clone();
    all.push(MenuItem::new("At…").key("remind/at").on_select_tx(move |s: &mut State, tx: &mut Tx| open(s, Ask::Reminder(to.clone()), tx)));
    if s.task(t).is_some_and(|t| t.remind_at.is_some()) {
        all.push(MenuItem::new("Clear reminder").key("remind/clear").on_select_tx(set(t, Value::Null)));
    }
    all
}

/// The same under the reminders' button, for a card that was dropped on it.
pub fn remind_menu(s: &State, t: &TaskRef) -> Option<El> {
    let task = s.task(t)?;
    let iso = huntaway_client::logic::board::iso;
    let line = |label: &str| {
        ui::tap(format!("remind/{label}"), label)
            .w_full()
            .h(28.0)
            .px(8.0)
            .radius(6.0)
            .hover(theme::hover())
            .child(text(label.to_owned()).font(type_::NAV).color(theme::fg()))
    };
    let presets = s.zone.presets(s.now).into_iter().map(|(label, at)| {
        let t = t.clone();
        line(label).on_press(move |s: &mut State| {
            s.over = None;
            s.update_task(&t, json!({ "remind_at": iso(at) }));
        })
    });
    let to = t.clone();
    let at = line("At…").on_press(move |s: &mut State, tx: &mut Tx| open(s, Ask::Reminder(to.clone()), tx));
    Some(
        ui::popover("remind", "board/reminders", Side::Bottom, Align::Start, 230.0)
            .role("menu")
            .label("Remind me")
            .modal_tx(true, State::close_over)
            .child(text(format!("Remind me of {}", task.key)).font(TextStyle::new(12.0, 500.0)).color(theme::muted()).px(8.0).py(6.0))
            .children(presets)
            .child(at),
    )
}

/// The columns a task can be moved to by a menu: all but the last, which has a line for each way to end.
pub fn places() -> impl Iterator<Item = Status> {
    COLUMNS
        .into_iter()
        .filter(|c| *c != Status::Done)
        .flat_map(|c| if c == Status::InReview { vec![c, huntaway_client::logic::kanban::QUEUE] } else { vec![c] })
}

/// An empty column's words, in the middle.
pub fn hint(what: &str) -> El {
    col().w_full().child(text(what.to_owned()).font(type_::SMALL).color(theme::faint()).align(Align::Center).w_full().wrap().px(8.0).py(24.0))
}

/// The icon of a menu's line that has one.
pub fn menu_icon(item: MenuItem, glyph: &'static rune::Icon) -> MenuItem {
    item.lead(ui::icon(glyph, 13.0, theme::muted()))
}

/// What the menus call a reminder that is set.
pub fn bell() -> &'static rune::Icon {
    &icons::BELL
}
