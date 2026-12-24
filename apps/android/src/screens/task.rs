//! A task: what it is, its thread and where to write to its agent (apps/mobile/src/app/task/[host]/[id].tsx).

use std::collections::HashMap;
use std::sync::Arc;

use huntaway_client::logic::board::{AgentState, STATUSES, agent_note, background_idle, status_label, unread_in_review};
use huntaway_client::logic::thread::held_todos;
use huntaway_client::model::{Status, Task, Todo};
use rune::{Cx, El, Tx, col, el, row, spacer, text};
use serde_json::{Value, json};

use crate::screens::action::{self, Action};
use crate::screens::composer::{self, Bar};
use crate::screens::{markdown, page, thread};
use crate::state::{Screen, Sheet, State, TaskRef};
use crate::theme::{self, space, type_};
use crate::ui::{self, Kind, Mark};
use crate::{icons, icons::Icon};

#[derive(Default)]
pub struct Ui {
    own: HashMap<TaskRef, Own>,
}

#[derive(Default)]
struct Own {
    /// Starting and stopping the agent.
    action: Action,
    moving: Action,
    /// Its fresh review was seen: the host was told once.
    seen: bool,
}

impl Ui {
    fn own(&mut self, t: &TaskRef) -> &mut Own {
        self.own.entry(t.clone()).or_default()
    }
}

pub fn of<'a>(s: &'a State, t: &TaskRef) -> Option<&'a Arc<Task>> {
    s.board.tasks.get(&(t.host.clone(), t.id.clone()))
}

/// Tells the host of an unread review that the open task shows.
pub fn mark_read(s: &mut State) {
    let Some(Screen::Task(t)) = s.stack.last().cloned() else { return };
    let Some(fresh) = of(s, &t).map(|task| unread_in_review(task)) else { return };
    let own = s.task.own(&t);
    if fresh && !own.seen {
        call(s, &t, "tasks.update", json!({ "id": t.id, "patch": { "review_unread": false } }));
    }
    s.task.own(&t).seen = fresh;
}

/// A call whose answer nobody waits for.
fn call(s: &mut State, t: &TaskRef, method: &str, payload: Value) {
    if let Some(client) = &s.client {
        let answer = client.call(&t.host, method, payload);
        s.when(answer, |_, _, _| {});
    }
}

fn pr_label(url: &str) -> String {
    let number = url.split_once("/pull/").map_or("", |(_, n)| n.split(|c: char| !c.is_ascii_digit()).next().unwrap_or(""));
    if number.is_empty() { "Pull request".into() } else { format!("PR #{number}") }
}

pub fn header(s: &State, t: &TaskRef) -> El {
    let title = of(s, t).map_or("", |task| &task.key);
    let at = t.clone();
    let more = (!title.is_empty()).then(|| {
        ui::icon_button("task/more", "More", icons::ELLIPSIS_HORIZONTAL, theme::fg()).on_press(move |s: &mut State| s.sheet = Some(Sheet::TaskMenu(at.clone())))
    });
    row().w_full().items_center().child(ui::header_title(title)).child(spacer()).children(more)
}

pub fn view(s: &State, t: &TaskRef, cx: &mut Cx<State>) -> El {
    let page = col().w_full().h_full().min_h(0.0);
    let Some(task) = of(s, t) else { return page.child(ui::empty("Loading the task…", None, None)) };
    let bar = Bar {
        running: task.running,
        queued: task.queued_message.as_deref(),
        queueable: task.running && task.steerable && !background_idle(task),
        placeholder: "Message the agent",
    };
    page.child(summary(s, t, task)).child(thread::view(s, t, task, "No messages yet.", cx)).child(composer::view(s, t, &bar))
}

/// A pill to press, with a finger's room around it.
fn press_pill(key: &str, label: &str, pill: El) -> El {
    ui::tap(key, label).shrink().py(8.0).my(-8.0).child(pill)
}

fn summary(s: &State, t: &TaskRef, task: &Task) -> El {
    let opens = |sheet: fn(TaskRef) -> Sheet| {
        let t = t.clone();
        move |s: &mut State| s.sheet = Some(sheet(t.clone()))
    };
    let status = status_label(task.status);
    let status = press_pill("task/status", &format!("Status: {status}. Move"), ui::pill(status, theme::status_color(task.status), Mark::Dot))
        .on_press(opens(Sheet::TaskMove));
    let agent = agent_note(task).map(|(state, label)| {
        let (color, mark) = match state {
            AgentState::Working => (theme::blue(), Mark::Busy),
            AgentState::Queued => (theme::faint(), Mark::Icon(icons::TIME_OUTLINE)),
            _ => (theme::muted(), Mark::Icon(icons::TIME_OUTLINE)),
        };
        ui::pill(&label, color, mark)
    });
    let pr = task.pr_url.as_deref().filter(|u| !u.is_empty()).map(|url| {
        let (color, glyph) = match task.pr_checks.as_ref().map(|c| c.outcome.as_str()) {
            Some("failed") => (theme::red(), icons::CLOSE_CIRCLE_OUTLINE),
            Some("passed") => (theme::green(), icons::CHECKMARK_CIRCLE_OUTLINE),
            _ => (theme::accent(), icons::GIT_PULL_REQUEST_OUTLINE),
        };
        let label = pr_label(url);
        let url = url.to_owned();
        press_pill("task/pr", &label, ui::pill(&label, color, Mark::Icon(glyph)))
            .role("link")
            .on_press(move |_: &mut State, tx: &mut Tx| page::open_in_browser(&url, tx))
    });
    let todos = (!task.todos.is_empty()).then(|| {
        let done = task.todos.iter().filter(|x| x.status == "completed").count();
        let all = task.todos.len();
        let pill = ui::pill(&format!("{done}/{all}"), theme::muted(), Mark::Icon(icons::CHECKBOX_OUTLINE));
        press_pill("task/todos", &format!("Todos: {done} of {all} done"), pill).on_press(opens(Sheet::TaskDetails))
    });
    let why = task.attention_reason.as_deref().filter(|_| task.status == Status::NeedsAttention).map(|why| {
        row()
            .w_full()
            .gap(space::SM)
            .padding(space::SM)
            .radius(8.0)
            .fill(theme::amber().alpha(0.1))
            .child(ui::icon(icons::ALERT_CIRCLE, 16.0, theme::amber()))
            .child(text(why.to_owned()).font(type_::MUTED).color(theme::amber()).grow(1.0).shrink().wrap())
    });
    let own = s.task.own.get(t);
    let errors = own.into_iter().flat_map(|o| [&o.action.error, &o.moving.error]).flatten().map(|e| ui::error_text(e));
    let title = rune::tok::TextStyle::new(18.0, 600.0).lh(24.0);
    let head = col()
        .w_full()
        .px(space::LG)
        .pb(space::MD)
        .gap(space::SM)
        .child(text(task.title.clone()).role("heading").font(title).color(theme::fg()).w_full().max_lines(3))
        .child(row().w_full().flex_wrap().items_center().gap(6.0).child(status).children(agent).children(pr).children(todos))
        .children(why)
        .children(errors);
    col().w_full().child(head).child(el().w_full().h(1.0).fill(theme::line()))
}

fn todos(list: &[Todo]) -> El {
    let rows = list.iter().enumerate().map(|(i, todo)| {
        let (glyph, color) = match todo.status.as_str() {
            "completed" => (icons::CHECKMARK_CIRCLE, theme::green()),
            "in_progress" => (icons::ELLIPSIS_HORIZONTAL_CIRCLE, theme::blue()),
            _ => (icons::ELLIPSE_OUTLINE, theme::faint()),
        };
        let done = todo.status == "completed";
        let words = text(todo.text.clone()).font(type_::BODY).color(if done { theme::muted() } else { theme::fg() }).grow(1.0).shrink().wrap();
        let words = if done { words.strike(0, todo.text.len(), None) } else { words };
        row().key(format!("{i}:{}", todo.text)).w_full().gap(space::SM).child(el().pt(2.0).child(ui::icon(glyph, 17.0, color))).child(words)
    });
    col().w_full().gap(6.0).children(rows)
}

fn close(s: &mut State, tx: &mut Tx) {
    s.close_sheet(tx);
}

pub fn sheet(s: &State, sheet: &Sheet, cx: &mut Cx<State>) -> El {
    let insets = ui::sheet_insets(cx);
    let (Sheet::TaskMenu(t) | Sheet::TaskMove(t) | Sheet::TaskDetails(t) | Sheet::TaskHeld(t, _)) = sheet else { return el() };
    let Some(task) = of(s, t) else { return ui::sheet("", insets, ui::empty("Loading the task…", None, None), None, close) };
    match sheet {
        Sheet::TaskMenu(_) => ui::sheet(&task.key, insets, menu(s, t, task), None, close),
        Sheet::TaskMove(_) => ui::sheet("Move to", insets, statuses(t, task), None, close),
        Sheet::TaskHeld(_, to) => held(t, task, *to, insets),
        _ => ui::sheet("Details", insets, details(task, cx), None, close),
    }
}

fn line(key: &str, glyph: Icon, label: &str, detail: Option<&str>, danger: bool) -> El {
    let ink = if danger { theme::red() } else { theme::muted() };
    ui::sheet_row(format!("task/menu/{key}"), label, detail, Some(ui::icon(glyph, 20.0, ink)), false, danger)
}

fn menu(s: &State, t: &TaskRef, task: &Task) -> El {
    let opens = |sheet: fn(TaskRef) -> Sheet| {
        let t = t.clone();
        move |s: &mut State| s.sheet = Some(sheet(t.clone()))
    };
    let busy = s.task.own.get(t).is_some_and(|o| o.action.busy());
    let (glyph, label) = if task.running { (icons::STOP_CIRCLE_OUTLINE, "Stop the agent") } else { (icons::PLAY_CIRCLE_OUTLINE, "Start the agent") };
    let (at, running) = (t.clone(), task.running);
    let agent = line("agent", glyph, label, None, running).disabled(busy).opacity(if busy { 0.45 } else { 1.0 }).on_press(move |s: &mut State, tx: &mut Tx| {
        s.close_sheet(tx);
        let t = at.clone();
        let (method, payload) = if running { ("tasks.stop", json!({ "id": at.id })) } else { ("tasks.send", json!({ "id": at.id, "text": "" })) };
        action::run(s, &at.host, method, payload, move |s| &mut s.task.own(&t).action, |_, _, _| {});
    });
    let pr = task.pr_url.clone().filter(|u| !u.is_empty()).map(|url| {
        line("pr", icons::GIT_PULL_REQUEST_OUTLINE, "Open the pull request", Some(url.strip_prefix("https://github.com/").unwrap_or(&url)), false)
            .on_press(move |_: &mut State, tx: &mut Tx| page::open_in_browser(&url, tx))
    });
    let web = (!s.link.url.is_empty()).then(|| {
        let url = format!("{}/t/{}", s.link.url, t.id);
        line("web", icons::OPEN_OUTLINE, "Open on the web", None, false).on_press(move |_: &mut State, tx: &mut Tx| page::open_in_browser(&url, tx))
    });
    col()
        .w_full()
        .gap(2.0)
        .child(agent)
        .child(line("move", icons::SWAP_HORIZONTAL_OUTLINE, "Move to…", Some(status_label(task.status)), false).on_press(opens(Sheet::TaskMove)))
        .child(line("details", icons::INFORMATION_CIRCLE_OUTLINE, "Details", Some("Description and todos"), false).on_press(opens(Sheet::TaskDetails)))
        .children(pr)
        .children(web)
}

fn statuses(t: &TaskRef, task: &Task) -> El {
    let rows = STATUSES.into_iter().map(|status| {
        let label = status_label(status);
        let lead = el().mx(6.0).child(ui::dot(theme::status_color(status)));
        let t = t.clone();
        ui::sheet_row(format!("task/move/{label}"), label, None, Some(lead), status == task.status, false)
            .on_press(move |s: &mut State, tx: &mut Tx| pick(s, &t, status, tx))
    });
    col().w_full().gap(2.0).children(rows)
}

fn pick(s: &mut State, t: &TaskRef, to: Status, tx: &mut Tx) {
    s.close_sheet(tx);
    s.task.own(t).moving.error = None;
    let Some(task) = of(s, t).cloned() else { return };
    if task.status == to {
        return;
    }
    if held_todos(&task, to).is_empty() {
        shift(s, t, json!({ "status": to }));
    } else {
        s.sheet = Some(Sheet::TaskHeld(t.clone(), to));
    }
}

/// Moves the task on the board at once, and says why if its host refuses.
fn shift(s: &mut State, t: &TaskRef, patch: Value) {
    let Some(client) = &s.client else { return };
    let answer = client.update_task(&t.host, &t.id, patch);
    let t = t.clone();
    s.when(answer, move |s, answer, _| s.task.own(&t).moving.error = answer.err().map(|e| e.text));
}

fn held(t: &TaskRef, task: &Task, to: Status, insets: (f32, f32)) -> El {
    let items = held_todos(task, to);
    let say = |words: String| text(words).font(type_::MUTED).color(theme::muted()).w_full().wrap();
    let these = if items.len() == 1 { "This item isn't" } else { "These items aren't" };
    let body = col()
        .w_full()
        .px(space::SM)
        .gap(space::SM)
        .child(say(format!("{} stays In progress until its agent's todo list is complete. {these} done:", task.key)))
        .child(todos(&items))
        .child(say(format!("Its agent can finish them, or you can move it to {} anyway.", status_label(to))));
    let t = t.clone();
    let go = ui::button("task/held/move", "Move anyway", Kind::Primary, ui::Look::default()).on_press(move |s: &mut State, tx: &mut Tx| {
        s.close_sheet(tx);
        shift(s, &t, json!({ "status": to, "todos_override": true }));
    });
    let cancel = ui::button("task/held/cancel", "Cancel", Kind::Ghost, ui::Look::default()).on_press(close);
    let foot = row().w_full().justify_end().gap(space::SM).child(cancel).child(go);
    ui::sheet("The todo list isn't complete", insets, body, Some(foot), close)
}

fn details(task: &Task, cx: &Cx<State>) -> El {
    let inner = || col().w_full().px(space::SM).gap(space::SM);
    let said = if task.description.trim().is_empty() {
        text("No description.").font(type_::FAINT).color(theme::faint())
    } else {
        markdown::view(&task.description, cx.window_size().0 - 4.0 * space::SM, false)
    };
    let branch = task.branch.as_ref().map(|branch| {
        row()
            .w_full()
            .items_center()
            .gap(space::SM)
            .child(ui::icon(icons::GIT_BRANCH_OUTLINE, 15.0, theme::muted()))
            .child(text(branch.clone()).font(type_::CODE).color(theme::muted()).grow(1.0).shrink().wrap_anywhere().selectable(true))
    });
    let list = (!task.todos.is_empty())
        .then(|| col().w_full().child(ui::section("task/details/todos", "Todos", None, Some(task.todos.len()), None)).child(inner().child(todos(&task.todos))));
    col().w_full().child(inner().child(said).children(branch)).children(list)
}
