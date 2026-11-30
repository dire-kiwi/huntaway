//! A project's automations in GPUI (HE-141, G5.3 of docs/plan/rust/04-milestones.md): the Automations section of its
//! settings (settings/Automations.tsx and settings/automations/): tasks created, or messages sent to a task, on a
//! schedule or from a webhook.
//!
//! The section is drawn by the settings page ([`SettingsPage::project_automations`], from project.rs): the list is
//! `automations.list` read through [`SettingsPage::query`] (read again on the board's `automations_changed`, which
//! huntaway-client's query triggers follow), each row's switch, Run now and delete are `automations.update`, `.run` and
//! `.delete` through [`SettingsPage::mutate`] and [`SettingsPage::ask`], and a row's run history is `automations.runs`.
//! What the section keeps while it shows (the editor or test delivery open, the histories open, the runs on their way)
//! is a [`Local`] in the element's keyed state. The editor ([`editor::AutomationEditor`]) and the test delivery
//! ([`delivery::TestDelivery`]) are entities of their own, drawn as dialogs over the page.
//!
//! - [`text`]: what a row says (`text.ts`); [`draft`]: the editor's form and what saving sends (`draft.ts`).
//!
//! Not ported: the assistant's routines (task/Routines.tsx, G3.7's), which share the row and the editor; their
//! `message_assistant` action and the profile owner are kept in [`draft`] for them.

pub mod delivery;
pub mod draft;
pub mod editor;
pub mod text;

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, Hsla, IntoElement, ParentElement, SharedString,
    Styled, Window, div, prelude::*, px,
};
use huntaway_client::board::{Board, HostItem};
use huntaway_client::query::QueryOptions;
use huntaway_protocol::contracts::{
    Action, Automation, AutomationList, AutomationRun, AutomationRunStatus, AutomationRuns,
    RunOutcome, RunSource, Trigger,
};
use huntaway_protocol::domain::Project;
use huntaway_widgets::controls::{Button, Toggle};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, Status, icon};
use serde_json::json;

use crate::settings::SettingsPage;
use crate::settings::parts::{error_line, time_ago};
use delivery::TestDelivery;
use editor::AutomationEditor;

/// What the section keeps while it shows.
#[derive(Default)]
pub struct Local {
    editor: Option<Entity<AutomationEditor>>,
    testing: Option<Entity<TestDelivery>>,
    /// The rows whose run history is open.
    open: HashSet<String>,
    /// The rows whose Run now is on its way.
    running: HashSet<String>,
}

/// What an automation belongs to: its host, profile and project.
#[derive(Clone)]
pub struct Owner {
    pub host: String,
    pub profile_id: String,
    pub project_id: String,
    pub project_key: String,
}

/// The name of the change a row's switch and Run now make: its failure shows under the list.
const CHANGE: &str = "automations-change";

/// A run's status in its colour (`RunStatus`): for a routine's run in a thread of its own, how its agent ended.
pub fn run_status(run: &AutomationRun) -> (&'static str, Hsla) {
    if run.status == AutomationRunStatus::Ok
        && let Some(o) = run.outcome
    {
        return match o {
            RunOutcome::Quiet => ("Quiet", theme::faint().into()),
            RunOutcome::Reported => ("Reported", tw::emerald_400().into()),
            RunOutcome::Asked => (
                "Waiting for you",
                theme::status(Status::NeedsAttention).into(),
            ),
            RunOutcome::Stopped => ("Stopped", theme::muted().into()),
            RunOutcome::Failed => ("Failed", tw::red_400().into()),
        };
    }
    if run.status == AutomationRunStatus::Ok && run.task.as_ref().is_some_and(|t| t.running) {
        return ("Working", theme::status(Status::InProgress).into());
    }
    match run.status {
        AutomationRunStatus::Ok => ("Ran", tw::emerald_400().into()),
        AutomationRunStatus::Failed => ("Failed", tw::red_400().into()),
        AutomationRunStatus::Rejected => ("Rejected", tw::red_400().into()),
        AutomationRunStatus::Running => ("Running", theme::status(Status::InProgress).into()),
        AutomationRunStatus::Pending => (
            "Waiting to coalesce",
            theme::status(Status::InProgress).into(),
        ),
        AutomationRunStatus::Coalesced => ("Coalesced", theme::muted().into()),
        AutomationRunStatus::Skipped => ("Skipped", theme::status(Status::NeedsAttention).into()),
        AutomationRunStatus::Filtered => ("Filtered out", theme::faint().into()),
        AutomationRunStatus::Duplicate => ("Duplicate", theme::faint().into()),
    }
}

fn source_label(s: RunSource) -> &'static str {
    match s {
        RunSource::Schedule => "Schedule",
        RunSource::Webhook => "Webhook",
        RunSource::Manual => "Run now",
    }
}

/// What a project automation does, as its row says (`ProjectAutomationRow`'s `what`).
pub fn what_text(a: &Automation, board: &Board, project_key: &str) -> String {
    match &a.action {
        Action::CreateTask {
            title,
            start,
            model,
            effort,
            ..
        } => {
            let runs_with: Vec<String> = [
                model.clone().filter(|m| !m.is_empty()),
                effort
                    .as_ref()
                    .filter(|e| !e.is_empty())
                    .map(|e| format!("{e} effort")),
            ]
            .into_iter()
            .flatten()
            .collect();
            format!(
                "Creates \"{title}\"{}{}",
                if *start { " and starts its agent" } else { "" },
                if runs_with.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", runs_with.join(", "))
                }
            )
        }
        Action::SendToTask { task_id, .. } => match board.tasks.get(task_id) {
            Some(t) => format!("Messages {project_key}-{} {}", t.number, t.title),
            None => "Messages a task".into(),
        },
        Action::MessageAssistant { .. } => "Messages the assistant".into(),
    }
}

impl SettingsPage {
    /// The project's Automations section (`ProjectAutomations`).
    pub(crate) fn project_automations(
        &mut self,
        project: &HostItem<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let host = project.host_id.to_string();
        let owner = Owner {
            host: host.clone(),
            profile_id: project.profile_id.clone(),
            project_id: project.id.clone(),
            project_key: project.key.clone(),
        };
        let state = window.use_keyed_state(
            SharedString::from(format!("automations-{}", project.id)),
            cx,
            |_, _| Local::default(),
        );
        let read = self.query(
            &host,
            "automations.list",
            json!({"project_id": project.id}),
            QueryOptions::default(),
            cx,
        );
        let (data, failed) = match read.value {
            Some(Ok(v)) => (serde_json::from_value::<AutomationList>(v).ok(), None),
            Some(Err(e)) => (None, Some(e.to_string())),
            None => (None, None),
        };
        let board = self.client.board().get();
        let this = cx.entity().downgrade();
        let tz = data.as_ref().map(|d| d.time_zone.clone());

        let new_button = {
            let (state, owner, client, tz, this) = (
                state.clone(),
                owner.clone(),
                self.client.clone(),
                tz.clone(),
                this.clone(),
            );
            Button::new("automation-new")
                .small()
                .icon(Icon::Plus, 13.)
                .label("New automation")
                .on_click(move |_, window, cx| {
                    open_editor(&state, &owner, &client, None, tz.clone(), &this, window, cx)
                })
        };
        let mut out: Vec<AnyElement> = vec![div().flex().child(new_button).into_any_element()];
        let list = data.as_ref().map(|d| d.automations.clone());
        if let Some(list) = list.as_ref().filter(|l| !l.is_empty()) {
            let local = state.read(cx);
            let (open, running) = (local.open.clone(), local.running.clone());
            let mut rows = div()
                .flex()
                .flex_col()
                .rounded(px(6.))
                .border_1()
                .border_color(theme::alpha(theme::line(), 0.7));
            for (i, a) in list.iter().enumerate() {
                let history = open.contains(&a.id).then(|| self.run_history(&host, a, cx));
                let row = self.automation_row(
                    a,
                    &owner,
                    &board,
                    tz.as_ref(),
                    &state,
                    open.contains(&a.id),
                    running.contains(&a.id),
                    history,
                    window,
                    cx,
                );
                rows = rows.child(
                    div()
                        .when(i > 0, |d| {
                            d.border_t_1()
                                .border_color(theme::alpha(theme::line(), 0.7))
                        })
                        .child(row),
                );
            }
            out.push(rows.into_any_element());
        }
        if list.as_ref().is_some_and(|l| l.is_empty()) {
            out.push(
                div()
                    .text_px(12.)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("No automations yet."))
                    .into_any_element(),
            );
        }
        if let Some(e) = self.action(CHANGE).error.or(failed) {
            out.push(error_line(e).into_any_element());
        }
        let local = state.read(cx);
        if let Some(e) = &local.editor {
            out.push(e.clone().into_any_element());
        }
        if let Some(t) = &local.testing {
            out.push(t.clone().into_any_element());
        }
        // `space-y-3`.
        vec![
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .children(out)
                .into_any_element(),
        ]
    }

    /// An automation's row (`AutomationRow`): its switch, name and trigger, Run now, Edit and delete, and its last and
    /// next run, which open its run history.
    #[allow(clippy::too_many_arguments)]
    fn automation_row(
        &mut self,
        a: &Automation,
        owner: &Owner,
        board: &Board,
        tz: Option<&huntaway_protocol::contracts::HostTimeZone>,
        state: &Entity<Local>,
        open: bool,
        running: bool,
        history: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        let id = a.id.clone();
        let webhook = matches!(a.trigger, Trigger::Webhook { .. });
        let detail = what_text(a, board, &owner.project_key);
        let name_color: Hsla = if a.enabled {
            theme::fg().into()
        } else {
            theme::faint().into()
        };
        let toggle = {
            let (this, id, host) = (this.clone(), id.clone(), owner.host.clone());
            Toggle::new(
                SharedString::from(format!("automation-on-{id}")),
                a.enabled,
                div().hidden(),
            )
            .on_change(move |v, _, cx| {
                let _ = this.update(cx, |p, cx| {
                    p.mutate(
                        CHANGE,
                        &host,
                        "automations.update",
                        json!({"id": id, "patch": {"enabled": v}}),
                        |_, _, _| {},
                        cx,
                    )
                });
            })
        };
        let edit = {
            let (state, owner, client, tz, a, this) = (
                state.clone(),
                owner.clone(),
                self.client.clone(),
                tz.cloned(),
                a.clone(),
                this.clone(),
            );
            Rc::new(move |window: &mut Window, cx: &mut App| {
                open_editor(
                    &state,
                    &owner,
                    &client,
                    Some(a.clone()),
                    tz.clone(),
                    &this,
                    window,
                    cx,
                )
            })
        };
        let name = div()
            .id(SharedString::from(format!("automation-name-{id}")))
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .h_full()
            .cursor_pointer()
            .on_click({
                let edit = edit.clone();
                move |_, window, cx| edit(window, cx)
            })
            .child(
                div()
                    .h(px(19.5))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_px(13.)
                    .text_color(name_color)
                    .child(icon(
                        if webhook { Icon::Webhook } else { Icon::Clock },
                        13.,
                        theme::muted(),
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .medium()
                            .child(huntaway_a11y::text(a.name.clone())),
                    ),
            )
            .child(
                div()
                    .h(px(17.25))
                    .min_w_0()
                    .truncate()
                    .text_px(11.5)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(format!(
                        "{} · {detail}",
                        text::trigger_text(&a.trigger, tz)
                    ))),
            );
        let run_button = {
            let (this, state, id, host, a, client) = (
                this.clone(),
                state.clone(),
                id.clone(),
                owner.host.clone(),
                a.clone(),
                self.client.clone(),
            );
            Button::new(SharedString::from(format!("automation-run-{id}")))
                .small()
                .ghost()
                .disabled(running)
                .title(if webhook {
                    "Send it a test delivery"
                } else {
                    "Run it now, whether or not it's on"
                })
                .icon(Icon::Play, 12.)
                .label(if webhook { "Test" } else { "Run now" })
                .on_click(move |_, _, cx| {
                    if webhook {
                        let testing = cx.new(|cx| {
                            let state = state.downgrade();
                            TestDelivery::new(
                                client.clone(),
                                host.clone(),
                                a.clone(),
                                Rc::new(move |cx: &mut App| {
                                    let _ = state.update(cx, |s, cx| {
                                        s.testing = None;
                                        cx.notify();
                                    });
                                }),
                                cx,
                            )
                        });
                        state.update(cx, |s, cx| {
                            s.testing = Some(testing);
                            cx.notify();
                        });
                        return;
                    }
                    state.update(cx, |s, cx| {
                        s.running.insert(id.clone());
                        cx.notify();
                    });
                    let (state, id2) = (state.clone(), id.clone());
                    let _ = this.update(cx, |p, cx| {
                        p.mutate(
                            CHANGE,
                            &host,
                            "automations.run",
                            json!({"id": id}),
                            move |_, _, cx| {
                                state.update(cx, |s, cx| {
                                    s.running.remove(&id2);
                                    cx.notify();
                                });
                            },
                            cx,
                        )
                    });
                })
        };
        let edit_button = {
            let edit = edit.clone();
            Button::new(SharedString::from(format!("automation-edit-{id}")))
                .small()
                .ghost()
                .label("Edit")
                .on_click(move |_, window, cx| edit(window, cx))
        };
        let delete_button = {
            let (this, id, host, name) =
                (this.clone(), id.clone(), owner.host.clone(), a.name.clone());
            Button::new(SharedString::from(format!("automation-delete-{id}")))
                .small()
                .ghost()
                .title("Delete")
                .icon(Icon::Trash2, 13.)
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |p, cx| {
                        p.ask(
                            format!("Delete automation {name}"),
                            format!(
                                "Delete the automation \"{name}\"? Its run history goes with it."
                            ),
                            "Delete automation",
                            true,
                            host.clone(),
                            "automations.delete",
                            json!({"id": id}),
                            cx,
                        )
                    });
                })
        };

        // The last and next run, which open the history.
        let last = a.last_run.as_ref();
        let small = |t: String| div().flex_none().child(huntaway_a11y::text(t));
        let mut line = div()
            .id(SharedString::from(format!("automation-runs-{id}")))
            .mt(px(4.))
            .h(px(17.25))
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .text_px(11.5)
            .text_color(theme::faint())
            .hover(|s| s.text_color(theme::muted()))
            .cursor_pointer()
            .on_click({
                let (state, id) = (state.clone(), id.clone());
                move |_, _, cx| {
                    state.update(cx, |s, cx| {
                        if !s.open.remove(&id) {
                            s.open.insert(id.clone());
                        }
                        cx.notify();
                    })
                }
            })
            .child(div().flex_none().child(icon(
                if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                12.,
                theme::faint(),
            )));
        match last {
            Some(run) => {
                let word = if webhook && run.source == RunSource::Webhook {
                    "delivery"
                } else {
                    "run"
                };
                let (status, color) = run_status(run);
                line = line
                    .child(small(format!("Last {word} {}:", time_ago(&run.created_at))))
                    .child(
                        div()
                            .flex_none()
                            .text_color(color)
                            .child(huntaway_a11y::text(status)),
                    )
                    .children(run.task.as_ref().map(|t| {
                        div()
                            .min_w_0()
                            .truncate()
                            .child(huntaway_a11y::text(t.key.clone()))
                    }));
            }
            None => {
                line = line.child(div().child(huntaway_a11y::text(if webhook {
                    "No deliveries yet"
                } else {
                    "Hasn't run yet"
                })))
            }
        }
        if a.enabled
            && let Some(next) = &a.next_run_at
        {
            line = line.child(
                div()
                    .id(SharedString::from(format!("automation-next-{id}")))
                    .ml_auto()
                    .flex_none()
                    .tooltip(huntaway_widgets::tooltip::text(text::locale_string(next)))
                    .child(huntaway_a11y::text(format!(
                        "Next {} ({})",
                        text::time_until(next, huntaway_widgets::time::now_ms()),
                        text::local_time(next)
                    ))),
            );
        }
        if !a.enabled {
            line = line.child(
                div()
                    .ml_auto()
                    .flex_none()
                    .child(huntaway_a11y::text("Off")),
            );
        }
        let _ = window;
        div()
            .px(px(12.))
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .h(px(37.))
                    .items_center()
                    .gap(px(12.))
                    .child(toggle)
                    .child(name)
                    .child(run_button)
                    .child(edit_button)
                    .child(delete_button),
            )
            .child(line)
            .children(history)
            .into_any_element()
    }

    /// An automation's latest runs and deliveries (`RunHistory`), read again as they change.
    fn run_history(&mut self, host: &str, a: &Automation, cx: &mut Context<Self>) -> AnyElement {
        let read = self.query(
            host,
            "automations.runs",
            json!({"id": a.id}),
            QueryOptions::default(),
            cx,
        );
        let runs = match read.value {
            None => return div().into_any_element(),
            Some(Err(e)) => {
                return div()
                    .mt(px(8.))
                    .child(error_line(e.to_string()))
                    .into_any_element();
            }
            Some(Ok(v)) => match serde_json::from_value::<AutomationRuns>(v) {
                Ok(r) => r.runs,
                Err(e) => {
                    return div()
                        .mt(px(8.))
                        .child(error_line(e.to_string()))
                        .into_any_element();
                }
            },
        };
        if runs.is_empty() {
            return div()
                .mt(px(8.))
                .pl(px(16.))
                .text_px(11.5)
                .text_color(theme::faint())
                .child(huntaway_a11y::text("Nothing yet."))
                .into_any_element();
        }
        let router = self.router.clone();
        let mut list = div()
            .id(SharedString::from(format!("automation-history-{}", a.id)))
            .mt(px(8.))
            .max_h(px(288.))
            .overflow_y_scroll()
            .pl(px(16.))
            .flex()
            .flex_col()
            .gap(px(4.));
        for r in runs {
            let (status, color) = run_status(&r);
            let task = r.task_id.clone().map(|id| match &r.task {
                None => div()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("(task deleted)"))
                    .into_any_element(),
                Some(t) => {
                    let router = router.clone();
                    div()
                        .id(SharedString::from(format!("run-task-{}", r.id)))
                        .min_w_0()
                        .truncate()
                        .text_color(theme::muted())
                        .hover(|s| s.text_color(theme::fg()).underline())
                        .tooltip(huntaway_widgets::tooltip::text(t.title.clone()))
                        .on_click(move |_, _, _| {
                            if let Some(r) = &router {
                                r.open_task(&id, None, false);
                            }
                        })
                        .child(
                            div()
                                .flex()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .font_family(theme::MONO)
                                        .child(huntaway_a11y::text(t.key.clone())),
                                )
                                .child(huntaway_a11y::text(t.title.clone())),
                        )
                        .into_any_element()
                }
            });
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .text_px(11.5)
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .w(px(64.))
                                    .flex_none()
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(time_ago(&r.created_at))),
                            )
                            .child(
                                div()
                                    .w(px(64.))
                                    .flex_none()
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(source_label(r.source))),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(color)
                                    .child(huntaway_a11y::text(status)),
                            )
                            .children(r.event.clone().map(|e| {
                                div()
                                    .flex_none()
                                    .font_family(theme::MONO)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(e))
                            }))
                            .when(r.count > 1, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(format!("×{}", r.count))),
                                )
                            })
                            .children(task)
                            .children(r.cost_usd.filter(|c| *c != 0.).map(|c| {
                                div()
                                    .ml_auto()
                                    .flex_none()
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(text::usd(c)))
                            })),
                    )
                    .children(
                        r.detail
                            .clone()
                            .filter(|_| r.status != AutomationRunStatus::Duplicate)
                            .map(|d| {
                                div()
                                    .pl(px(136.))
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(d))
                            }),
                    ),
            );
        }
        list.into_any_element()
    }
}

/// Opens the editor on `automation`, or on a new one.
#[allow(clippy::too_many_arguments)]
fn open_editor(
    state: &Entity<Local>,
    owner: &Owner,
    client: &huntaway_client::Client,
    automation: Option<Automation>,
    tz: Option<huntaway_protocol::contracts::HostTimeZone>,
    page: &gpui::WeakEntity<SettingsPage>,
    window: &mut Window,
    cx: &mut App,
) {
    let weak = state.downgrade();
    let page = page.clone();
    let editor = cx.new(|cx| {
        AutomationEditor::new(
            owner.clone(),
            client.clone(),
            automation,
            tz,
            Rc::new(move |cx: &mut App| {
                // A save hides the switch's or run's failure under the list.
                let _ = page.update(cx, |p, cx| {
                    if let Some(a) = p.actions.get_mut(CHANGE) {
                        a.error = None;
                    }
                    cx.notify();
                });
            }),
            Rc::new(move |cx: &mut App| {
                let _ = weak.update(cx, |s, cx| {
                    s.editor = None;
                    cx.notify();
                });
            }),
            window,
            cx,
        )
    });
    state.update(cx, |s, cx| {
        s.editor = Some(editor);
        cx.notify();
    });
}
