//! The task's agent in its details (details/AgentSection.tsx): where it runs, its session, how long it has been at it,
//! what it has cost, and its config, which can change until it first starts.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::*, px};
use huntaway_client::board::{Board, HostItem};
use huntaway_protocol::domain::Task;
use huntaway_widgets::agent::agent_mark;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::json;

use super::TaskView;
use super::details::COLLAPSED_KEY;
use super::model;
use super::section::row;

impl TaskView {
    /// The task's agent: where it runs, its session, what it has cost, its config (`AgentSection`), collapsible.
    pub(super) fn agent_section(
        &mut self,
        task: &HostItem<Task>,
        board: &Board,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = *self.details.agent_open.get_or_insert_with(|| {
            self.store
                .as_ref()
                .and_then(|s| s.raw(COLLAPSED_KEY))
                .and_then(|v| serde_json::from_str::<serde_json::Value>(&v).ok())
                .and_then(|v| v.get("agent").and_then(serde_json::Value::as_bool))
                .is_some_and(|collapsed| !collapsed)
        });
        let this = cx.entity();
        let heading = super::section::collapsible_heading("Agent", open);
        let toggle = div()
            .id("agent-toggle")
            .child(heading)
            .on_click(move |_, _, cx| {
                this.update(cx, |v, cx| {
                    let on = !open;
                    v.details.agent_open = Some(on);
                    if let Some(s) = &v.store {
                        let mut kept = s
                            .raw(COLLAPSED_KEY)
                            .and_then(|v| {
                                serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(
                                    &v,
                                )
                                .ok()
                            })
                            .unwrap_or_default();
                        kept.insert("agent".into(), json!(!on));
                        s.set_raw(
                            COLLAPSED_KEY,
                            Some(&serde_json::Value::Object(kept).to_string()),
                        );
                    }
                    cx.notify();
                })
            });
        let body = open.then(|| {
            let config = self.config_row(task, board, cx);
            let now = huntaway_widgets::time::now_ms();
            let created = crate::data::parse_time(&task.created_at)
                .map(|ms| huntaway_widgets::time::time_ago(ms, now))
                .unwrap_or_default();
            // `ActivityTime`: how long its agent has been at it.
            let working = task
                .run_started_at
                .as_deref()
                .filter(|_| task.running)
                .and_then(crate::data::parse_time)
                .map(|start| huntaway_a11y::text(huntaway_widgets::time::duration(now - start)));
            div()
                .when(board.hosts.len() > 1, |d| {
                    let host = board.hosts.iter().find(|h| h.id == *task.host_id);
                    d.child(row(
                        "Host",
                        huntaway_a11y::text(host.map_or_else(
                            || task.host_id.chars().take(8).collect(),
                            |h| h.name.clone(),
                        )),
                    ))
                })
                .child(row(
                    "Session",
                    match &task.session_id {
                        Some(s) => div()
                            .mono()
                            .text_px(11.)
                            .child(huntaway_a11y::text(s.clone())),
                        None => div().child(huntaway_a11y::text("—")),
                    },
                ))
                .when_some(working, |d, time| d.child(row("Working", time)))
                .children(
                    task.agent_wait
                        .as_ref()
                        .filter(|_| task.running)
                        .map(|w| row("Waiting", huntaway_a11y::text(crate::model::wait_title(w)))),
                )
                .child(row(
                    "Cost",
                    huntaway_a11y::text(model::cost(task.cost_usd).unwrap_or_else(|| "—".into())),
                ))
                .children(config)
                .when(!task.auto_allow.is_empty(), |d| {
                    d.child(row(
                        "Allowed",
                        huntaway_a11y::text(task.auto_allow.join(", ")),
                    ))
                })
                .child(row(
                    "Created",
                    div()
                        .id("created-at")
                        .flex()
                        .tooltip(huntaway_widgets::tooltip::text(
                            crate::automations::text::locale_string(&task.created_at),
                        ))
                        .child(huntaway_a11y::text(created)),
                ))
                .into_any_element()
        });
        super::section::section_node(
            div()
                .flex_none()
                .border_b_1()
                .border_color(theme::line())
                .px(px(16.))
                .py(px(16.)),
            div()
                .flex()
                .items_center()
                .justify_between()
                .when(open, |d| d.mb(px(10.)))
                .child(toggle),
        )
        .children(body)
        .into_any_element()
    }

    /// The thread's agent config (`ConfigRow`).
    fn config_row(
        &self,
        task: &HostItem<Task>,
        board: &Board,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(current) = model::task_config(board, &task.host_id, task) else {
            return task.session_id.is_some().then(|| {
                row("Config", huntaway_a11y::text("Claude's default config")).into_any_element()
            });
        };
        let project = model::project_of(board, &task.host_id, task).map(|p| &*p.item);
        let mut configs = model::available_configs(board, &task.host_id, &task.profile_id, project);
        if !configs.iter().any(|c| c.id == current.id) {
            configs.insert(0, current);
        }
        let value: AnyElement = if task.session_id.is_none() && !task.running && configs.len() > 1 {
            let options = configs
                .iter()
                .map(|c| SelectOption::new(c.id.clone(), c.name.clone()))
                .collect();
            let (this, t) = (cx.entity().downgrade(), task.clone());
            div()
                .flex()
                .child(
                    Select::new("task-config", current.id.clone(), options)
                        .h(px(24.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(theme::line())
                        .bg(theme::panel())
                        .px(px(4.))
                        .text_px(12.)
                        .text_color(theme::fg())
                        .on_change(move |v, _, cx| {
                            let patch = json!({ "claude_config_id": v.to_string() });
                            let _ = this
                                .update(cx, |view, cx| view.change(&t, "config", patch, true, cx));
                        }),
                )
                .into_any_element()
        } else {
            let mark = huntaway_widgets::agent::Agent::parse(
                serde_json::to_value(current.agent)
                    .ok()
                    .as_ref()
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default(),
            );
            div()
                .id("config-name")
                .flex()
                .items_center()
                .gap(px(6.))
                .tooltip(huntaway_widgets::tooltip::text(current.config_dir.clone()))
                .child(huntaway_a11y::text(current.name.clone()))
                .child(agent_mark(mark, 12., theme::muted()))
                .into_any_element()
        };
        let err = self.details.errs.get("config").cloned().map(|e| {
            div()
                .text_px(11.5)
                .text_color(tw::red_400())
                .child(huntaway_a11y::text(e))
        });
        Some(row("Config", div().child(value).children(err)).into_any_element())
    }
}
