//! A project's workflows on a task: the tabs their steps write in, and the list to run them from
//! (apps/web/src/components/task/Workflows.tsx).

use std::rc::Rc;
use std::time::Duration;

use huntaway_client::logic::flows::{Mood, Node, Run, Runs, Step};
use huntaway_client::logic::kanban::time_ago;
use huntaway_client::model::Task;
use rune::tok::TextStyle;
use rune::{El, col, row, spacer, text};
use serde_json::json;

use crate::action::Action;
use crate::details::{error_of, faint, small_button};
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, markdown, task};

/// A step ends without the task changing, so its runs are asked for while they are looked at.
const EVERY: Duration = Duration::from_secs(5);

/// What the workflows did with `task`, once that is known.
pub fn runs(s: &State, t: &TaskRef, task: &Task) -> Option<Rc<Runs>> {
    if task.kind != "task" || task.project_id.is_none() {
        return None;
    }
    s.read_as::<Runs>(&t.host, "workflows.runsOfTask", json!({ "task_id": t.id }), Some(EVERY)).is().cloned()
}

pub fn tab(s: &State, t: &TaskRef, task: &Task, label: &str, width: f32) -> El {
    let inner = width.min(760.0) - 48.0;
    let body = match runs(s, t, task) {
        None => vec![faint("Loading…")],
        Some(runs) => {
            let shown = runs.of_tab(label);
            if shown.is_empty() {
                vec![faint("Nothing here yet: a workflow's steps show their output here once they run.")]
            } else {
                shown.into_iter().map(|(run, steps)| block(s, t, task, run, &steps, inner)).collect()
            }
        }
    };
    ui::scroller("flow").w_full().grow(1.0).items_center().child(col().w(inner + 48.0).padding(24.0).gap(24.0).children(body))
}

fn block(s: &State, t: &TaskRef, task: &Task, run: &Run, steps: &[(&Node, &Step)], width: f32) -> El {
    let dim = |said: String| text(said).font(type_::SMALL).color(theme::faint());
    let busy = s.task.of(t, "workflow").is_some_and(Action::busy);
    let ghost = |key: String, title: &str, glyph, off: bool| {
        ui::button(key, title, Kind::Ghost, Look { icon: Some(glyph), busy: false, disabled: off || busy }).h(24.0).px(8.0)
    };
    let who = t.clone();
    let does = if run.state == "running" {
        let id = run.id.clone();
        Some(ghost(format!("flow/stop/{id}"), "Stop", &icons::SQUARE, false).on_press(move |s: &mut State| {
            task::act(s, &who, "workflow", "workflows.stopRun", json!({ "id": id }), |s, _| s.reread(&["workflows.runsOfTask"]));
        }))
    } else {
        run.workflow_name.as_ref().map(|_| {
            let help = if task.running { "Wait for the agent to finish" } else { "Run the workflow on this task again" };
            let id = run.workflow_id.clone();
            ghost(format!("flow/again/{}", run.id), "Run again", &icons::PLAY, task.running).help(help).on_press(move |s: &mut State| start(s, &who, &id))
        })
    };
    let why = run.detail.as_ref().filter(|d| run.state == "stopped" && !d.is_empty()).map(|d| dim(format!("· {d}")).w(0.0).grow(1.0).truncate());
    let head = row()
        .key("head")
        .w_full()
        .items_center()
        .gap(6.0)
        .child(ui::icon(&icons::WORKFLOW, 12.0, theme::faint()))
        .child(text(run.workflow_name.clone().unwrap_or_else(|| "A deleted workflow".into())).font(type_::SMALL).color(theme::muted()).shrink().truncate())
        .child(dim(format!("· {}", run.said(s.now))))
        .children(why)
        .child(spacer().key("space"))
        .children(does);
    let several = steps.len() > 1;
    let steps = steps.iter().map(|(n, step)| one(t, n, step, several, if several { width - 22.0 } else { width }));
    col().key(format!("run/{}", run.id)).w_full().gap(12.0).child(head).children(steps).children(error_of(s.task.of(t, "workflow"), ""))
}

fn one(t: &TaskRef, n: &Node, step: &Step, several: bool, width: f32) -> El {
    let (said, mood) = step.said();
    let ink = match mood {
        Mood::Working => theme::status(huntaway_client::model::Status::InReview),
        Mood::Good => theme::green(),
        Mood::Issues => theme::amber_ink(),
        Mood::Failed => theme::red(),
        Mood::Quiet => theme::faint(),
    };
    let mark = match mood {
        Mood::Working => ui::spinner(12.0, ink),
        Mood::Good => ui::icon(&icons::CIRCLE_CHECK, 12.0, ink),
        Mood::Issues | Mood::Failed => ui::icon(&icons::TRIANGLE_ALERT, 12.0, ink),
        Mood::Quiet => ui::icon(&icons::CIRCLE_SLASH, 12.0, ink),
    };
    let dim = |said: String| text(said).font(type_::SMALL).color(theme::faint());
    let head = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(mark)
        .child(text(said).font(TextStyle::new(13.0, 500.0)).color(ink))
        .child(dim(format!("· {}", n.name)))
        .children(step.label.as_ref().filter(|l| !l.is_empty()).map(|l| dim(format!("· {l}"))));
    let issues = step.issues.iter().filter(|_| step.port.as_deref() != Some("pass")).enumerate().map(|(i, said)| {
        let number = text(format!("{}.", i + 1)).font(type_::SMALL.lh(22.4)).color(theme::faint()).w(20.0);
        row().key(format!("issue/{i}")).w_full().child(number).child(col().w(0.0).grow(1.0).child(markdown::view(said, width - 20.0, false)))
    });
    let ended = !matches!(step.state.as_str(), "running" | "skipped");
    let said = step.text.as_ref().filter(|said| ended && !said.is_empty()).map(|said| markdown::view(said, width, false).key("said"));
    let thread = step.thread_id.as_ref().map(|id| {
        let to = TaskRef { host: t.host.clone(), id: id.clone() };
        let look = Look { icon: Some(&icons::MESSAGE_SQUARE_TEXT), ..Look::default() };
        let go = ui::button(format!("flow/thread/{id}"), "Thread", Kind::Ghost, look).h(26.0).px(8.0);
        row().key("thread").child(go.on_press(move |s: &mut State| s.open_task(to.clone())))
    });
    let shape = col().key(format!("step/{}", n.id)).w_full().gap(8.0).child(head).children(issues).children(said).children(thread);
    if several { shape.padding(10.0).radius(6.0).border(1.0, theme::line()) } else { shape }
}

fn start(s: &mut State, t: &TaskRef, flow: &str) {
    task::act(s, t, "workflow", "workflows.run", json!({ "id": flow, "task_id": t.id }), |s, _| s.reread(&["workflows.runsOfTask"]));
}

/// The project's workflows, each to run on the task by hand.
pub fn list(s: &State, t: &TaskRef, task: &Task) -> Option<Vec<El>> {
    let runs = runs(s, t, task).filter(|r| !r.workflows.is_empty())?;
    let busy = s.task.of(t, "workflow").is_some_and(Action::busy);
    let line = |w: &huntaway_client::logic::flows::Flow| {
        let last = runs.last_of(&w.id);
        let going = last.is_some_and(|r| r.state == "running");
        let when = last.map(|r| match (going, r.waits_for_agent()) {
            (false, _) => time_ago(&r.created_at, s.now),
            (true, true) => "waiting for the agent".into(),
            _ => "running".into(),
        });
        let name = text(w.name.clone()).font(type_::NAV).color(if w.enabled { theme::muted() } else { theme::faint() }).w(0.0).grow(1.0).truncate();
        let name = if w.enabled { name } else { name.help("Off: it runs only by hand") };
        let run = if going {
            ui::spinner(12.0, theme::status(huntaway_client::model::Status::InReview))
        } else {
            let (who, id) = (t.clone(), w.id.clone());
            let help = if task.running { "Wait for the agent to finish" } else { "Run it on this task now" };
            small_button(&format!("flow/run/{}", w.id), "Run", Kind::Ghost, Look { icon: Some(&icons::PLAY), busy: false, disabled: busy || task.running })
                .label(format!("Run {}", w.name))
                .help(help)
                .on_press(move |s: &mut State| start(s, &who, &id))
        };
        row()
            .key(format!("flow/{}", w.id))
            .w_full()
            .min_h(26.0)
            .items_center()
            .gap(8.0)
            .child(name)
            .children(when.map(|w| text(w).font(type_::FAINT).color(theme::faint())))
            .child(run)
    };
    Some(runs.workflows.iter().map(line).chain(error_of(s.task.of(t, "workflow"), "")).collect())
}
