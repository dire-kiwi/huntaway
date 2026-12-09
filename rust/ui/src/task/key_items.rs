//! The column beside a task's thread and its other tabs (details/KeyItems.tsx, HE-31): what there is to know about the
//! task while following it, each part only when it has something to say. Everything that's set by hand is in the Details
//! tab (details.rs), which also has all of this for a view too narrow for the column.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::board::{Board, HostItem};
use huntaway_protocol::domain::{DocumentLabel, Resolution, Status, Task, TaskKind, WorktreeState};
use huntaway_widgets::break_all::break_all;
use huntaway_widgets::status::{resolution_badge, status_icon};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};

use super::TaskView;
use super::details::todos_section;
use super::model::{self, facts};
use super::section::{error, section};
use crate::board::reads::{MergeWorkMark, PreviewDot, marks_merge_work};

impl TaskView {
    /// The column beside the thread and the other tabs (KeyItems.tsx): what there is to know while following it.
    pub(crate) fn key_items(
        &mut self,
        task: &HostItem<Task>,
        board: &Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fx = facts(task);
        let mut col = div().flex().flex_col();
        if !fx.lasting {
            let now = huntaway_widgets::time::now_ms();
            let time = if task.running
                && let Some(start) = task
                    .run_started_at
                    .as_deref()
                    .and_then(crate::data::parse_time)
            {
                huntaway_widgets::time::duration(now - start)
            } else {
                crate::data::parse_time(&task.last_activity_at)
                    .map(|ms| huntaway_widgets::time::time_ago(ms, now))
                    .unwrap_or_default()
            };
            let spent = model::cost(task.cost_usd);
            let line = div()
                .child(huntaway_a11y::open(
                    Node::new(Role::Generic).attr("data-status", task.status.as_str()),
                ))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_px(12.5)
                .line_height(px(18.75))
                .text_color(theme::fg())
                .child(status_icon(model::widget_status(task.status), 13))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(huntaway_a11y::text(model::status_label(task.status))),
                )
                .children(
                    task.resolution
                        .filter(|_| task.status == Status::Done)
                        .map(|r| {
                            let r = match r {
                                Resolution::Done => huntaway_widgets::status::Resolution::Done,
                                Resolution::NotDone => {
                                    huntaway_widgets::status::Resolution::NotDone
                                }
                                Resolution::WontFix => {
                                    huntaway_widgets::status::Resolution::WontFix
                                }
                            };
                            div()
                                .text_px(11.5)
                                .child(resolution_badge(window, r, 11.5))
                                .a11y(Node::new(Role::Text).text(r.label()))
                        }),
                )
                .child(
                    div()
                        .ml_auto()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .text_px(11.5)
                        .text_color(theme::faint())
                        .when(task.running, |d| {
                            d.child(huntaway_widgets::status::running_dot())
                        })
                        .child(huntaway_a11y::text(time))
                        .children(spent.map(|s| {
                            div()
                                .id("spent")
                                .tooltip(huntaway_widgets::tooltip::text("What its agent has cost"))
                                .child(huntaway_a11y::text(format!("· {s}")))
                        })),
                );
            let body = div()
                .child(line)
                .children(self.status_notes(task, window, cx));
            col = col.child(section("Status", None, Some(body.into_any_element())));
        }
        // G3.7: the assistant's tracked work.
        if fx.assistant {
            col = col.child(crate::assistant::tracked::section_of(
                task,
                board,
                &self.client,
                self.store.as_ref(),
                self.router.as_ref(),
                window,
                cx,
            ));
        }
        col = col.children(todos_section(task));
        // HE-112: the thread's subagents.
        if let Some(thread) = self.thread_entity(task, window, cx) {
            let reveal = self.to_thread(cx);
            col = col.children(crate::thread::agents::subagents_section(
                &thread,
                self.store.as_ref(),
                reveal,
                window,
                cx,
            ));
        }
        if task.kind == TaskKind::Task
            && fx.code
            && let Some(url) = &task.pr_url
        {
            let body = div()
                .text_px(12.5)
                .child(huntaway_widgets::links::pr_icon(
                    url.clone(),
                    true,
                    theme::fg(),
                ))
                .children(self.failed_checks(task, cx));
            col = col.child(section("Pull request", None, Some(body.into_any_element())));
        }
        if !fx.lasting
            && let Some(url) = &task.preview_url
        {
            let shown = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .unwrap_or(url)
                .to_owned();
            let body = div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .text_px(12.5)
                .child(PreviewDot {
                    url: url.clone(),
                    host: task.host_id.to_string(),
                    label: false,
                    client: Some(self.client.clone()),
                })
                .child(
                    huntaway_widgets::links::link("preview-url", url.clone().into())
                        .min_w_0()
                        .truncate()
                        .text_color(theme::fg())
                        .hover(|s| s.underline())
                        .child(huntaway_a11y::text(shown)),
                );
            col = col.child(section("Preview", None, Some(body.into_any_element())));
        }
        // G5.3: the project's workflows, and how each last ran on the task.
        if let Some(list) = crate::workflows::run::workflows_list(&self.client, task, window, cx) {
            col = col.child(section("Workflows", None, Some(list)));
        }
        // HE-34: the plugins' panels for it.
        col = col.children(self.plugin_sections(task, window, cx));
        // HE-148: the generated images attached to it.
        col = col.children(crate::images::section(
            &self.client,
            self.router.as_ref(),
            task,
            board,
            window,
            cx,
        ));
        col = col
            .children(self.fanout_section(task, board))
            .children(crate::sets::set_section(task, board, self.router.as_ref()));
        if fx.group_task || model::task_labels(task).contains(&DocumentLabel::Plan) {
            col = col.child(self.created_tasks_section(task, board));
        }
        if task.kind == TaskKind::Task && fx.code && !task.depends_on.is_empty() {
            col = col.child(section(
                "Depends on",
                None,
                Some(self.dependencies(task, board, true, cx)),
            ));
        }
        col = col.children(self.merges_sections(task, board, true, cx));
        if fx.code && (task.branch.is_some() || task.worktree_error.is_some()) {
            let busy = matches!(
                task.worktree_state,
                WorktreeState::SettingUp | WorktreeState::TearingDown
            );
            let body =
                div()
                    .children(task.branch.clone().map(|b| {
                        div()
                            .flex()
                            .items_start()
                            .gap(px(6.))
                            .mono()
                            .text_px(11.5)
                            .text_color(theme::muted())
                            .child(div().mt(px(2.)).child(
                                huntaway_widgets::links::BranchIcon::new(b.clone(), theme::faint()),
                            ))
                            .child(div().min_w_0().child(break_all(b, 0.)))
                    }))
                    // HE-51: what there is to merge, while it's in review.
                    .when(marks_merge_work(task), |d| {
                        d.child(div().mt(px(6.)).child(MergeWorkMark {
                            task: task.clone(),
                            client: Some(self.client.clone()),
                            line: true,
                        }))
                    })
                    .when(busy || task.worktree_state == WorktreeState::Error, |d| {
                        d.child(
                            div()
                                .mt(px(6.))
                                .text_px(12.)
                                .text_color(if busy {
                                    theme::status(huntaway_widgets::Status::InProgress).into()
                                } else {
                                    gpui::Hsla::from(tw::red_300())
                                })
                                .child(huntaway_a11y::text(format!(
                                    "Worktree {}",
                                    task.worktree_state.as_str().replace('_', " ")
                                ))),
                        )
                    })
                    .children(
                        task.worktree_error
                            .clone()
                            .map(|e| error(e).mt(px(6.)).mono().text_px(11.)),
                    );
            col = col.child(section("Branch", None, Some(body.into_any_element())));
        }
        col.into_any_element()
    }
}
