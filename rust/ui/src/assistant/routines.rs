//! The Routines tab of a profile's assistant (`task/Routines.tsx`): its profile's automations that wake it, each with
//! its next run, its last result (quiet, reported, skipped and why), what it has cost, and Run now, pause, edit and
//! delete: G5.3's `automations.*` with the profile as owner, read again on `automations_changed`.

use std::collections::HashSet;

use gpui::{
    AnyElement, AppContext, Context, Entity, Hsla, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::HostItem;
use huntaway_client::route::Router;
use huntaway_protocol::contracts::{
    Action, AssistantMode, Automation, AutomationList, AutomationRunStatus, AutomationRuns,
    RunSource, Trigger,
};
use huntaway_protocol::domain::Task;
use huntaway_widgets::controls::{Button, Toggle};
use huntaway_widgets::modal::ConfirmModal;
use std::rc::Rc;

use crate::automations::Owner;
use crate::automations::editor::AutomationEditor;
use gpui::App;
use huntaway_protocol::contracts::HostTimeZone;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::{Reads, decoded, mutate};
use crate::automations::run_status;
use crate::automations::text::{
    active_text, local_time, locale_string, time_until, trigger_text, usd,
};
use crate::settings::parts::{Para, time_ago};

/// What a routine does, as its row says: where it runs, and what its runs are checked against.
pub fn detail(a: &Automation) -> String {
    let mode = match &a.action {
        Action::MessageAssistant { mode, .. } if *mode == AssistantMode::Thread => {
            "in the assistant's thread"
        }
        _ => "in a fresh thread",
    };
    let guards: Vec<String> = [
        a.active_hours
            .as_ref()
            .map(|h| format!("active {}", active_text(h))),
        a.precheck
            .as_ref()
            .filter(|p| !p.is_empty())
            .map(|_| "with a precheck".to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect();
    if guards.is_empty() {
        mode.to_owned()
    } else {
        format!("{mode} · {}", guards.join(", "))
    }
}

/// The Routines tab of an assistant (`Routines`).
pub struct RoutinesView {
    client: Client,
    router: Option<Router>,
    reads: Reads,
    host: String,
    profile_id: String,
    error: Option<String>,
    open: HashSet<String>,
    running: HashSet<String>,
    confirm: Option<Entity<ConfirmModal>>,
    /// G5.3's editor, for a routine (an owner with no project).
    editor: Option<Entity<AutomationEditor>>,
    tz: Option<HostTimeZone>,
}

impl RoutinesView {
    /// Opens the editor on `automation`, or on a new routine (`AutomationEditor` with the profile as owner).
    fn open_editor(
        &mut self,
        automation: Option<Automation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = Owner {
            host: self.host.clone(),
            profile_id: self.profile_id.clone(),
            project_id: String::new(),
            project_key: String::new(),
        };
        let (saved, closed) = (cx.entity().downgrade(), cx.entity().downgrade());
        let (client, tz) = (self.client.clone(), self.tz.clone());
        let editor = cx.new(|cx| {
            AutomationEditor::new(
                owner,
                client,
                automation,
                tz,
                // A routine saved hides the error of a change before it.
                Rc::new(move |cx: &mut App| {
                    let _ = saved.update(cx, |v, cx| {
                        v.error = None;
                        cx.notify();
                    });
                }),
                Rc::new(move |cx: &mut App| {
                    let _ = closed.update(cx, |v, cx| {
                        v.editor = None;
                        cx.notify();
                    });
                }),
                window,
                cx,
            )
        });
        self.editor = Some(editor);
        cx.notify();
    }

    pub fn new(
        client: Client,
        router: Option<Router>,
        task: &HostItem<Task>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            reads: Reads::new(client.clone()),
            client,
            router,
            host: task.host_id.to_string(),
            profile_id: task.profile_id.clone(),
            error: None,
            open: HashSet::new(),
            running: HashSet::new(),
            confirm: None,
            editor: None,
            tz: None,
        }
    }

    fn change(&mut self, method: &'static str, payload: serde_json::Value, cx: &mut Context<Self>) {
        self.error = None;
        let host = self.host.clone();
        mutate(&self.client, &host, method, payload, cx, |v, r, _| {
            if let Err(why) = r {
                v.error = why;
            }
        });
    }

    fn ask_delete(&mut self, a: &Automation, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        let (client, host, id) = (self.client.clone(), self.host.clone(), a.id.clone());
        let modal = cx.new(|_| {
            ConfirmModal::new(
                format!("Delete routine {}", a.name),
                vec![
                    format!(
                        "Delete the routine \"{}\"? Its run history goes with it; its reports stay in the thread.",
                        a.name
                    )
                    .into(),
                ],
                "Delete routine",
                move |_, cx| {
                    let (client, host, id) = (client.clone(), host.clone(), id.clone());
                    cx.spawn(async move |_| {
                        client
                            .mutate(&host, "automations.delete", json!({"id": id}))
                            .await
                            .map(|_| ())
                            .map_err(|e| crate::task::model::error_text(&e).unwrap_or_default())
                    })
                },
                move |_, cx| {
                    let _ = me.update(cx, |v, cx| {
                        v.confirm = None;
                        cx.notify();
                    });
                },
            )
            .danger()
        });
        self.confirm = Some(modal);
        cx.notify();
    }

    /// A routine's row (`RoutineRow` over `AutomationRow`).
    fn row(
        &mut self,
        a: &Automation,
        tz: Option<&huntaway_protocol::contracts::HostTimeZone>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity();
        let id = a.id.clone();
        let webhook = matches!(a.trigger, Trigger::Webhook { .. });
        let open = self.open.contains(&id);
        let running = self.running.contains(&id);
        let toggle = {
            let (this, id) = (this.clone(), id.clone());
            Toggle::new(
                SharedString::from(format!("routine-on-{id}")),
                a.enabled,
                div().hidden(),
            )
            .on_change(move |on, _, cx| {
                let id = id.clone();
                this.update(cx, |v, cx| {
                    v.change(
                        "automations.update",
                        json!({"id": id, "patch": {"enabled": on}}),
                        cx,
                    )
                })
            })
        };
        let name_color: Hsla = if a.enabled {
            theme::fg().into()
        } else {
            theme::faint().into()
        };
        let name = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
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
                        "{} · {}",
                        trigger_text(&a.trigger, tz),
                        detail(a)
                    ))),
            );
        let aside = div()
            .id(SharedString::from(format!("routine-cost-{id}")))
            .flex_none()
            .text_right()
            .text_px(11.5)
            .text_color(theme::faint())
            .tooltip(huntaway_widgets::tooltip::text(
                "What its runs cost today, and all its runs kept",
            ))
            .child(div().child(huntaway_a11y::text(format!(
                "{} today{}",
                usd(a.cost_today_usd),
                a.budget_usd
                    .filter(|b| *b != 0.)
                    .map(|b| format!(" of {}", usd(b)))
                    .unwrap_or_default()
            ))))
            .child(div().child(huntaway_a11y::text(format!("{} in all", usd(a.cost_usd)))));
        let run = {
            let (this, id) = (this.clone(), id.clone());
            Button::new(SharedString::from(format!("routine-run-{id}")))
                .small()
                .ghost()
                .disabled(running)
                .title(if webhook {
                    "Run it now, with an empty delivery"
                } else {
                    "Run it now, whether or not it's on"
                })
                .icon(Icon::Play, 12.)
                .label("Run now")
                .on_click(move |_, _, cx| {
                    let id = id.clone();
                    this.update(cx, |v, cx| {
                        v.running.insert(id.clone());
                        v.error = None;
                        let (client, host) = (v.client.clone(), v.host.clone());
                        mutate(
                            &client,
                            &host,
                            "automations.run",
                            json!({"id": id}),
                            cx,
                            move |v, r, _| {
                                v.running.remove(&id);
                                if let Err(why) = r {
                                    v.error = why;
                                }
                            },
                        );
                    })
                })
        };
        let open_edit = {
            let (this, a) = (this.clone(), a.clone());
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let a = a.clone();
                this.update(cx, |v, cx| v.open_editor(Some(a), window, cx))
            })
        };
        let name = name
            .id(SharedString::from(format!("routine-name-{id}")))
            .cursor_pointer()
            .on_click({
                let open_edit = open_edit.clone();
                move |_, window, cx| open_edit(window, cx)
            });
        let edit = Button::new(SharedString::from(format!("routine-edit-{id}")))
            .small()
            .ghost()
            .label("Edit")
            .on_click(move |_, window, cx| open_edit(window, cx));
        let delete = {
            let (this, a) = (this.clone(), a.clone());
            Button::new(SharedString::from(format!("routine-delete-{id}")))
                .small()
                .ghost()
                .title("Delete")
                .icon(Icon::Trash2, 13.)
                .on_click(move |_, _, cx| this.update(cx, |v, cx| v.ask_delete(&a, cx)))
        };
        let mut line = div()
            .id(SharedString::from(format!("routine-runs-{id}")))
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
                let (this, id) = (this.clone(), id.clone());
                move |_, _, cx| {
                    this.update(cx, |v, cx| {
                        if !v.open.remove(&id) {
                            v.open.insert(id.clone());
                        }
                        cx.notify();
                    })
                }
            })
            .child(icon(
                if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                12.,
                theme::faint(),
            ));
        match &a.last_run {
            Some(last) => {
                let (status, color) = run_status(last);
                line = line
                    .child(div().flex_none().child(huntaway_a11y::text(format!(
                        "Last {}:",
                        time_ago(&last.created_at)
                    ))))
                    .child(
                        div()
                            .flex_none()
                            .text_color(color)
                            .child(huntaway_a11y::text(status)),
                    );
                if last.status != AutomationRunStatus::Ok
                    && let Some(d) = &last.detail
                {
                    line = line.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(d.trim_start_matches("Skipped: ").to_owned()),
                    );
                }
                if let (Some(t), Some(task_id)) = (&last.task, &last.task_id) {
                    let (router, task_id) = (self.router.clone(), task_id.clone());
                    line = line.child(
                        div()
                            .id(SharedString::from(format!("routine-last-task-{id}")))
                            .min_w_0()
                            .truncate()
                            .mono()
                            .hover(|s| s.text_color(theme::fg()).underline())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                if let Some(r) = &router {
                                    r.open_task(&task_id, None, false);
                                }
                            })
                            .child(huntaway_a11y::text(t.key.clone())),
                    );
                }
            }
            None => {
                line = line.child(div().child(if webhook {
                    "No deliveries yet"
                } else {
                    "Hasn't run yet"
                }))
            }
        }
        if a.enabled
            && let Some(next) = &a.next_run_at
        {
            line = line.child(
                div()
                    .id(SharedString::from(format!("routine-next-{id}")))
                    .ml_auto()
                    .flex_none()
                    .tooltip(huntaway_widgets::tooltip::text(locale_string(next)))
                    .child(huntaway_a11y::text(format!(
                        "Next {} ({})",
                        time_until(next, huntaway_widgets::time::now_ms()),
                        local_time(next)
                    ))),
            );
        }
        if !a.enabled {
            line = line.child(
                div()
                    .ml_auto()
                    .flex_none()
                    .child(huntaway_a11y::text("Paused")),
            );
        }
        let history = open.then(|| self.history(a, cx));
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
                    .child(aside)
                    .child(run)
                    .child(edit)
                    .child(delete),
            )
            .child(line)
            .children(history)
            .into_any_element()
    }

    /// A routine's latest runs (`RunHistory`).
    fn history(&mut self, a: &Automation, cx: &mut Context<Self>) -> AnyElement {
        let host = self.host.clone();
        let read = self
            .reads
            .get(&host, "automations.runs", json!({"id": a.id}), cx);
        let (runs, err) = decoded::<AutomationRuns>(&read);
        let Some(runs) = runs else {
            return div()
                .mt(px(8.))
                .children(err.map(|e| div().text_px(12.).text_color(tw::red_400()).child(e)))
                .into_any_element();
        };
        if runs.runs.is_empty() {
            return div()
                .mt(px(8.))
                .pl(px(16.))
                .text_px(11.5)
                .text_color(theme::faint())
                .child(huntaway_a11y::text("Nothing yet."))
                .into_any_element();
        }
        let mut list = div()
            .id(SharedString::from(format!("routine-history-{}", a.id)))
            .mt(px(8.))
            .max_h(px(288.))
            .overflow_y_scroll()
            .pl(px(16.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_px(11.5);
        for r in runs.runs {
            let (status, color) = run_status(&r);
            let source = match r.source {
                RunSource::Schedule => "Schedule",
                RunSource::Webhook => "Webhook",
                RunSource::Manual => "Run now",
            };
            list =
                list.child(
                    div()
                        .flex()
                        .flex_col()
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
                                        .child(time_ago(&r.created_at)),
                                )
                                .child(
                                    div()
                                        .w(px(64.))
                                        .flex_none()
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(source)),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(color)
                                        .child(huntaway_a11y::text(status)),
                                )
                                .children(r.task.as_ref().map(|t| {
                                    div().min_w_0().truncate().text_color(theme::muted()).child(
                                        huntaway_a11y::text(format!("{} {}", t.key, t.title)),
                                    )
                                }))
                                .children(r.cost_usd.filter(|c| *c != 0.).map(|c| {
                                    div()
                                        .ml_auto()
                                        .flex_none()
                                        .text_color(theme::faint())
                                        .child(usd(c))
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

impl Render for RoutinesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.reads.begin();
        let host = self.host.clone();
        let read = self.reads.get(
            &host,
            "automations.list",
            json!({"profile_id": self.profile_id}),
            cx,
        );
        let (data, failed) = decoded::<AutomationList>(&read);
        let tz = data.as_ref().map(|d| d.time_zone.clone());
        if tz.is_some() {
            self.tz = tz.clone();
        }
        let list = data.map(|d| d.automations);
        let rows: Vec<AnyElement> = list
            .iter()
            .flatten()
            .map(|a| self.row(a, tz.as_ref(), cx))
            .collect();
        self.reads.end();
        let new = {
            let this = cx.entity();
            Button::new("routine-new")
                .small()
                .icon(Icon::Plus, 13.)
                .label("New routine")
                .on_click(move |_, window, cx| {
                    this.update(cx, |v, cx| v.open_editor(None, window, cx))
                })
        };
        let mut col = div()
            .mx_auto()
            .max_w(px(768.))
            .px(px(20.))
            .py(px(20.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_1().min_w_0().child(Para::new(
                        "Routines wake your assistant on a schedule or a webhook. By default each run works in a thread of its own and posts a report here, or stays quiet when there's nothing new. Ask the assistant to set one up, or add one yourself.",
                        theme::muted(),
                        12.5,
                        18.75,
                    )))
                    .child(new),
            );
        if !rows.is_empty() {
            let mut boxed = div()
                .flex()
                .flex_col()
                .rounded(px(6.))
                .border_1()
                .border_color(alpha(theme::line(), 0.7));
            for (i, r) in rows.into_iter().enumerate() {
                boxed = boxed.child(
                    div()
                        .when(i > 0, |d| {
                            d.border_t_1().border_color(alpha(theme::line(), 0.7))
                        })
                        .child(r),
                );
            }
            col = col.child(boxed);
        }
        if list.as_ref().is_some_and(|l| l.is_empty()) {
            col = col.child(
                div()
                    .text_px(12.)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("No routines yet. Try asking the assistant: \"Every weekday at 8, check my inbox.\"")),
            );
        }
        if let Some(e) = self.error.clone().or(failed) {
            col = col.child(div().text_tw_xs().text_color(tw::red_400()).child(e));
        }
        div()
            .id("routines")
            .size_full()
            .overflow_y_scroll()
            .child(col)
            .children(self.confirm.clone())
            .children(self.editor.clone())
    }
}
