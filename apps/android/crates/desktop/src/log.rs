//! What the approval rules asked about or turned away (apps/web/src/components/task/ActionLog.tsx).

use std::time::Duration;

use huntaway_client::logic::approval::Logged;
use huntaway_client::logic::kanban::time_ago;
use huntaway_client::model::Task;
use rune::{El, col, row, spacer, text};
use serde_json::json;

use crate::details::{faint, small};
use crate::reads::Got;
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui;

const EVERY: Duration = Duration::from_secs(10);

pub fn tab(s: &State, t: &TaskRef, task: &Task, width: f32) -> El {
    let inner = width.min(760.0) - 48.0;
    let log = s.read_as::<Vec<Logged>>(&t.host, "approvalRules.log", json!({ "profile_id": task.profile_id }), Some(EVERY));
    let intro = faint("The calls the assistant's approval rules asked you about or turned away (see Rules in its details), newest first.");
    let body = match &log {
        Got::Asking => vec![faint("Loading…")],
        Got::Refused(why) => vec![ui::error_text(&format!("Couldn't load the log: {why}"))],
        Got::Is(all) if all.is_empty() => vec![small("Nothing yet: calls that a rule asks about or blocks are listed here.")],
        Got::Is(all) => vec![col().key("log").w_full().gap(8.0).role("list").label("Action log").children(all.iter().map(|a| line(s, t, a)))],
    };
    ui::scroller("actions").w_full().grow(1.0).items_center().child(col().w(inner + 48.0).padding(24.0).gap(12.0).child(intro).children(body))
}

fn line(s: &State, t: &TaskRef, a: &Logged) -> El {
    let (ink, fill) = match a.outcome.as_str() {
        "pending" => (theme::amber_ink(), theme::amber().alpha(0.1)),
        "allowed" => (theme::green(), theme::green().alpha(0.1)),
        "denied" | "blocked" => (theme::red(), theme::red().alpha(0.1)),
        _ => (theme::muted(), theme::hover()),
    };
    let head = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(text(a.tool_name.clone()).font(type_::CODE).color(theme::fg()).w(0.0).grow(1.0).truncate())
        .child(ui::tag(&a.outcome, ink, fill));
    let what = (!a.summary.is_empty()).then(|| text(a.summary.clone()).font(type_::SMALL).color(theme::muted()).w_full().max_lines(3).help(a.summary.clone()));
    let dim = |said: String| text(said).font(type_::FAINT).color(theme::faint());
    // A routine's run is another thread than the one whose log this is.
    let other = TaskRef { host: t.host.clone(), id: a.task_id.clone() };
    let other = s.task(&other).filter(|_| a.task_id != t.id).map(|task| {
        let said = format!("in {}", task.title);
        ui::tap(format!("log/{}/task", a.id), said.clone())
            .hover_brightness(1.4)
            .child(text(said).font(type_::FAINT).color(theme::accent()).max_w(260.0).truncate())
            .on_press(move |s: &mut State| s.open_task(other.clone()))
    });
    let foot = row()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(10.0)
        .child(dim(a.said()))
        .child(dim(format!("rule {} ({})", a.rule, a.decision)))
        .children(other)
        .child(spacer())
        .child(dim(time_ago(&a.created_at, s.now)).help(s.zone.date_time(&a.created_at)));
    col()
        .key(format!("log/{}", a.id))
        .role("listitem")
        .w_full()
        .padding(10.0)
        .gap(6.0)
        .radius(8.0)
        .border(1.0, theme::line())
        .child(head)
        .children(what)
        .child(foot)
}
