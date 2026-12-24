//! An open task (apps/web/src/components/task/TaskView.tsx): its header, its thread and what matters of it beside that.

use std::collections::HashMap;

use huntaway_client::logic::board::{epoch_ms, status_label};
use huntaway_client::logic::kanban::{can_run_agents, duration, time_ago};
use huntaway_client::model::{Status, Task};
use rune::tok::TextStyle;
use rune::{Cx, El, Tx, col, el, row, spacer, text};
use serde_json::json;

use crate::action::{self, Action};
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{board, composer, icons, thread};

/// How wide a task is shown at most, and from which width on it has the column of what matters.
const WIDE: f32 = 1400.0;
const WITH_ITEMS: f32 = 880.0;
const ITEMS: f32 = 320.0;
const EDGE: f32 = 32.0;

#[derive(Default)]
pub struct Ui {
    pub seen: Option<Seen>,
    /// Why the open task wasn't changed the last time.
    pub refused: Option<String>,
    /// Starting or stopping each task's agent.
    agents: HashMap<TaskRef, Action>,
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
        .shadow(20.0, 60.0, rune::Color::BLACK.alpha(0.5))
        .modal_tx(true, State::close_task);
    ui::over("task/over").center().child(card)
}

/// The task in `width` points.
pub fn panel(s: &State, t: &TaskRef, width: f32, cx: &mut Cx<State>) -> El {
    let shell = col().h_full().fill(theme::bg());
    let Some(task) = s.task(t).cloned() else {
        let said = if s.board.loaded { ui::prose("This task isn't on the board any more.").w(280.0) } else { ui::spinner(22.0, theme::accent()) };
        let close = ui::icon_button("task/close", "Close (Esc)", &icons::X, 28.0).on_press(State::close_task);
        return shell.child(row().w_full().padding(10.0).justify_end().child(close)).child(col().w_full().grow(1.0).center().child(said));
    };
    let items = width >= WITH_ITEMS;
    let room = if items { width - ITEMS - 1.0 } else { width };
    let talk = col().key("talk").w(room).h_full().child(thread::view(s, t, &task, room, cx)).child(composer::view(s, t, &task));
    let aside = items.then(|| row().key("aside").h_full().child(el().w(1.0).h_full().fill(theme::line())).child(key_items(s, &task)));
    let refused = s.task.refused.as_ref().map(|why| ui::error_bar("task/refused", why, |s| s.task.refused = None));
    let head = shell.child(header(s, t, &task)).child(ui::line().key("task/line")).children(refused);
    head.child(row().key("task/body").w_full().grow(1.0).min_h(0.0).child(talk).children(aside))
}

fn header(s: &State, t: &TaskRef, task: &Task) -> El {
    let project = s.project_of(task).map(|p| {
        row().key("project").items_center().gap(8.0).child(text(p.name.clone()).font(type_::NAV).color(theme::muted()).max_w(180.0).truncate()).child(ui::icon(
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
    let now = s.task.agents.get(t);
    let busy = now.is_some_and(Action::busy);
    let can = s.host(&t.host).is_some_and(can_run_agents);
    let acts = |key: &str, title: &str, glyph, method: &'static str, payload: serde_json::Value| {
        let t = t.clone();
        ui::button(key, title, Kind::Secondary, Look { icon: Some(glyph), busy, disabled: false }).on_press(move |s: &mut State| {
            let of = t.clone();
            action::run(s, &t.host, method, payload.clone(), move |s| s.task.agents.entry(of.clone()).or_default(), |_, _, _| {});
        })
    };
    let agent = if task.running {
        Some(acts("task/stop", "Stop", &icons::SQUARE, "tasks.stop", json!({ "id": t.id })))
    } else {
        (can && task.session_id.is_none() && task.status != Status::Done)
            .then(|| acts("task/start", "Start", &icons::PLAY, "tasks.send", json!({ "id": t.id, "text": "" })))
    };
    let (size, glyph) = if s.beside { ("Expand over the board", &icons::MAXIMIZE_2) } else { ("Show beside the board", &icons::MINIMIZE_2) };
    let failed = now.and_then(|a| a.error.as_deref()).map(|why| ui::error_text(why).key("error").w(220.0).max_lines(2));
    row()
        .key("task/header")
        .w_full()
        .h(48.0)
        .items_center()
        .gap(8.0)
        .pl(16.0)
        .pr(12.0)
        .children(project)
        .child(ui::icon(icons::agent(s.agent_of(task)), 13.0, theme::muted()))
        .child(text(task.key.clone()).font(TextStyle::new(12.0, 400.0).mono()).color(theme::faint()).selectable(true))
        .child(text(task.title.clone()).role("heading").font(TextStyle::new(13.5, 500.0)).color(theme::fg()).shrink().truncate())
        .child(star)
        .child(spacer().key("space"))
        .children(failed)
        .children(agent)
        .child(ui::icon_button("task/size", size, glyph, 28.0).on_press(|s: &mut State| s.beside = !s.beside))
        .child(ui::icon_button("task/close", "Close (Esc)", &icons::X, 28.0).on_press(State::close_task))
}

fn section(title: &str, body: Vec<El>) -> El {
    col()
        .key(title.to_owned())
        .w_full()
        .child(
            col().w_full().px(16.0).py(16.0).gap(8.0).child(text(title.to_uppercase()).font(type_::HEADING.tracking(0.5)).color(theme::faint())).children(body),
        )
        .child(ui::line())
}

fn key_items(s: &State, task: &Task) -> El {
    let since = task.run_started_at.as_deref().filter(|_| task.running).and_then(epoch_ms);
    let when = since.map_or_else(|| time_ago(&task.last_activity_at, s.now), |since| duration(s.now - since));
    let spent = board::cost(task.cost_usd).map(|c| text(format!("· {c}")).font(type_::FAINT).color(theme::faint()).help("What its agent has cost"));
    let status = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(ui::status_icon(task.status, 13.0))
        .child(text(status_label(task.status)).font(TextStyle::new(12.5, 400.0)).color(theme::fg()))
        .child(spacer())
        .children(task.running.then(|| ui::dot(6.0, theme::status(Status::InProgress)).key("dot")))
        .child(text(when).font(TextStyle::new(11.5, 400.0)).color(theme::faint()))
        .children(spent);
    let why = task.attention_reason.as_ref().filter(|_| task.status == Status::NeedsAttention).map(|why| board::reason(why, 0));
    let mut all = vec![section("Status", std::iter::once(status).chain(why).collect())];
    if !task.todos.is_empty() {
        let done = task.todos.iter().filter(|t| t.status == "completed").count();
        all.push(section(&format!("Todos {done}/{}", task.todos.len()), vec![board::todos(task, usize::MAX)]).key("Todos"));
    }
    if let Some(url) = task.pr_url.clone() {
        let ink = board::checks(task).map(|(said, ink)| text(said).font(type_::SMALL).color(ink));
        let link = ui::tap("task/pr", format!("Pull request {}", board::pr_label(&url)))
            .role("link")
            .gap(6.0)
            .child(ui::icon(&icons::GIT_PULL_REQUEST, 13.0, theme::muted()))
            .child(text(board::pr_label(&url)).font(TextStyle::new(12.5, 400.0)).color(theme::accent()))
            .on_press(move |_: &mut State, tx: &mut Tx| {
                let _opened = tx.open_url(&url);
            });
        all.push(section("Pull request", vec![row().w_full().items_center().gap(10.0).child(link).children(ink)]));
    }
    if let Some(branch) = &task.branch {
        let name =
            text(branch.clone()).font(TextStyle::new(11.5, 400.0).lh(17.0).mono()).color(theme::muted()).w(0.0).grow(1.0).wrap_anywhere().selectable(true);
        let line = row().w_full().gap(6.0).child(el().pt(2.0).child(ui::icon(&icons::GIT_BRANCH, 12.0, theme::faint()))).child(name);
        all.push(section("Branch", vec![line]));
    }
    ui::scroller("task/items").w(ITEMS).h_full().fill(theme::panel().alpha(0.5)).children(all)
}
