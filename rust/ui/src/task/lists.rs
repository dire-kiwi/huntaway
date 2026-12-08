//! The lists of tasks in a task's details: those its agent created (details/TaskLists.tsx' `CreatedTasksSection`) and
//! those it depends on (board/Dependencies.tsx). Those made from the same prompt are in merges.rs.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::board::{Board, HostItem};
use huntaway_client::route::Router;
use huntaway_protocol::domain::{Status, Task, TaskKind};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::status::status_icon;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, white};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::TaskView;
use super::merges::select_frame;
use super::model;
use super::section::{error, faint, note, section};

/// What a running task's agent does, in a list: waits, idles with its background work, or works.
pub(super) fn run_mark(t: &Task) -> Option<AnyElement> {
    t.running.then(|| {
        if t.agent_wait.is_some() {
            icon(Icon::Hourglass, 11., theme::muted()).into_any_element()
        } else if model::background_idle(t) {
            icon(Icon::MonitorPlay, 11., theme::muted()).into_any_element()
        } else {
            huntaway_widgets::status::running_dot().into_any_element()
        }
    })
}

/// Tasks to open, each with its status, key and title (`TaskList`).
fn task_list(tasks: &[&HostItem<Task>], router: Option<&Router>) -> AnyElement {
    div()
        .mx(px(-4.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .children(tasks.iter().map(|t| {
            let (open, router) = (t.id.clone(), router.cloned());
            div()
                .id(SharedString::from(format!("created-{}", t.id)))
                .flex()
                .w_full()
                .items_center()
                .gap(px(8.))
                .rounded(px(4.))
                .px(px(4.))
                .py(px(4.))
                .text_px(12.5)
                .cursor_pointer()
                .hover(|s| s.bg(theme::raised()))
                .on_click(move |_, _, _| {
                    if let Some(r) = &router {
                        r.open_task(&open, None, false);
                    }
                })
                .child(status_icon(model::widget_status(t.status), 14))
                .child(
                    div()
                        .flex_none()
                        .mono()
                        .text_px(11.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(t.key.clone())),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(t.title.clone())),
                )
                .children(run_mark(t))
                .a11y(Node::new(Role::Button))
        }))
        .into_any_element()
}

/// The tasks `task`'s agent created, in the order they were made: a group task's in its group's projects, then any
/// elsewhere, which don't count towards its progress.
fn created<'a>(
    board: &'a Board,
    task: &HostItem<Task>,
) -> (Vec<&'a HostItem<Task>>, Vec<&'a HostItem<Task>>) {
    let mut all: Vec<&HostItem<Task>> = board
        .tasks
        .values()
        .filter(|t| {
            t.kind == TaskKind::Task
                && t.host_id == task.host_id
                && t.created_by.as_deref() == Some(&task.id)
        })
        .collect();
    all.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    let group = model::is_group_task(task);
    all.into_iter().partition(|t| {
        !group
            || board.projects.iter().any(|p| {
                p.host_id == task.host_id
                    && t.project_id.as_deref() == Some(&p.id)
                    && p.group_name == task.group_name
            })
    })
}

impl TaskView {
    /// The tasks a group task's agent created, or a plan's, with how many are done (`CreatedTasksSection`).
    pub(super) fn created_tasks_section(&self, task: &HostItem<Task>, board: &Board) -> AnyElement {
        let group = model::is_group_task(task);
        let (own, elsewhere) = created(board, task);
        let done = own.iter().filter(|t| t.status == Status::Done).count();
        // `GroupTaskBadge`, `TaskTypeBadge`.
        let (label, mark, title) = match (group, own.len()) {
            (true, 0) => ("group task".to_owned(), Icon::Folder, None),
            (false, 0) => ("plan".to_owned(), Icon::ClipboardList, None),
            (true, n) => (format!("{done}/{n} done"), Icon::Folder, None),
            (false, n) => (
                format!("{done}/{n} done"),
                Icon::ClipboardList,
                Some(format!("Plan: {done} of the {n} tasks it created are done")),
            ),
        };
        let title = title.unwrap_or_else(|| {
            if group {
                "Group task: plans the work of the group's projects and creates their tasks".into()
            } else {
                model::label_info(huntaway_protocol::domain::DocumentLabel::Plan)
                    .1
                    .to_owned()
            }
        });
        let right = div()
            .id("created-progress")
            .flex()
            .items_center()
            .gap(px(4.))
            .text_px(11.5)
            .text_color(theme::accent())
            .tooltip(huntaway_widgets::tooltip::text(title))
            .child(icon(mark, if group { 11. } else { 12. }, theme::accent()))
            .child(huntaway_a11y::text(label))
            .into_any_element();
        let mut body = div().child(if own.is_empty() {
            note(if group {
                "None yet. Its agent plans the work and creates tasks in the group's projects."
            } else {
                "None yet. Once you're happy with the plan, ask its agent to break it into tasks."
            })
            .into_any_element()
        } else {
            task_list(&own, self.router.as_ref())
        });
        if !elsewhere.is_empty() {
            body = body
                .child(
                    div()
                        .id("created-elsewhere")
                        .mt(px(8.))
                        .mb(px(2.))
                        .text_px(11.5)
                        .text_color(theme::faint())
                        .tooltip(huntaway_widgets::tooltip::text(
                            "Tasks its agent created outside the group's projects. They don't count towards its progress.",
                        ))
                        .child(huntaway_a11y::text("Outside the group")),
                )
                .child(task_list(&elsewhere, self.router.as_ref()));
        }
        section("Tasks", Some(right), Some(body.into_any_element())).into_any_element()
    }

    /// The task's dependencies, with removing them and adding one (`Dependencies`); `list_only` leaves out adding.
    pub(super) fn dependencies(
        &mut self,
        task: &HostItem<Task>,
        board: &Board,
        list_only: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity();
        let project = model::project_of(board, &task.host_id, task).map(|p| &*p.item);
        let deps = model::dependencies(board, task);
        let mut body = div().flex().flex_col().gap(px(8.));
        if deps.is_empty() {
            body = body.child(faint("Starts whenever it's moved to In progress."));
        } else {
            let mut list = div().flex().flex_col().gap(px(2.));
            for d in &deps {
                let this = this.clone();
                let t = task.clone();
                let rest: Vec<String> = task
                    .depends_on
                    .iter()
                    .filter(|id| **id != d.id)
                    .cloned()
                    .collect();
                let group = SharedString::from(format!("dep-{}", d.id));
                let open = d.id.clone();
                let router = self.router.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("dep-row-{}", d.id)))
                        .group(group.clone())
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(6.))
                        .px(px(4.))
                        .py(px(4.))
                        .text_px(12.5)
                        .hover(|s| s.bg(white(0.03)))
                        .child(status_icon(model::widget_status(d.status), 13))
                        .child(
                            div()
                                .id(SharedString::from(format!("dep-open-{}", d.id)))
                                .flex()
                                .min_w_0()
                                .flex_1()
                                .items_center()
                                .gap(px(6.))
                                .on_click(move |_, _, _| {
                                    if let Some(r) = &router {
                                        r.open_task(&open, None, false);
                                    }
                                })
                                .child(
                                    div()
                                        .flex_none()
                                        .mono()
                                        .text_px(11.5)
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(model::task_key(d, project))),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_color(theme::muted())
                                        .group_hover(group.clone(), |s| s.text_color(theme::fg()))
                                        .child(huntaway_a11y::text(d.title.clone())),
                                ),
                        )
                        .when(model::is_merged(d), |r| {
                            r.child(
                                div()
                                    .flex_none()
                                    .text_px(11.)
                                    .text_color(theme::status(huntaway_widgets::Status::Done))
                                    .child(huntaway_a11y::text("merged")),
                            )
                        })
                        .when(!list_only, |r| {
                            r.child(
                                div()
                                    .id(SharedString::from(format!("dep-remove-{}", d.id)))
                                    .flex_none()
                                    .invisible()
                                    .group_hover(group, |s| s.visible())
                                    .tooltip(huntaway_widgets::tooltip::text(
                                        "Remove this dependency",
                                    ))
                                    .child(icon(Icon::X, 12., theme::faint()))
                                    .on_click(move |_, _, cx| {
                                        let rest = rest.clone();
                                        this.update(cx, |v, cx| {
                                            v.change(
                                                &t,
                                                "deps",
                                                json!({ "depends_on": rest }),
                                                true,
                                                cx,
                                            )
                                        })
                                    }),
                            )
                        }),
                );
            }
            body = body.child(list);
        }
        let unmet = deps.iter().filter(|d| !model::is_merged(d)).count();
        if unmet > 0
            && !model::dependency_queued(task)
            && !task.running
            && !matches!(task.status, Status::Done | Status::ReadyForMerge)
        {
            body = body.child(div().text_px(12.).text_color(theme::faint()).child(
                huntaway_a11y::text("Moved to In progress, it waits for these to be merged before its agent starts."),
            ));
        }
        let candidates = model::dependency_candidates(board, task);
        if !list_only && !candidates.is_empty() {
            let mut options = vec![SelectOption::new("", "Add a task it depends on…")];
            options.extend(candidates.iter().map(|c| {
                SelectOption::new(
                    c.id.clone(),
                    format!("{} {}", model::task_key(c, project), c.title),
                )
            }));
            let t = task.clone();
            let this = this.clone();
            body = body.child(
                select_frame(Select::new("add-dependency", "", options)).on_change(
                    move |v, _, cx| {
                        if v.is_empty() {
                            return;
                        }
                        let mut ids = t.depends_on.clone();
                        ids.push(v.to_string());
                        this.update(cx, |view, cx| {
                            view.change(&t, "deps", json!({ "depends_on": ids }), true, cx)
                        })
                    },
                ),
            );
        }
        body.children(self.details.errs.get("deps").cloned().map(error))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::extras::tests::task;

    fn made(id: &str, n: i64, patch: Value) -> (String, HostItem<Task>) {
        let mut t = task(id, n, "todo", None);
        let mut v = serde_json::to_value(&*t.item).unwrap();
        for (k, x) in patch.as_object().unwrap() {
            v[k] = x.clone();
        }
        t.item = std::sync::Arc::new(serde_json::from_value(v).unwrap());
        (id.to_owned(), t)
    }

    #[test]
    fn a_plan_lists_what_it_created_in_order() {
        let at = |n: i64| format!("2026-12-0{n}T00:00:00.000Z");
        let plan = made("plan", 1, json!({ "labels": ["plan"] }));
        let board = Board {
            tasks: std::sync::Arc::new(
                [
                    plan.clone(),
                    made(
                        "later",
                        3,
                        json!({ "created_by": "plan", "created_at": at(3) }),
                    ),
                    made(
                        "first",
                        4,
                        json!({ "created_by": "plan", "created_at": at(2) }),
                    ),
                    made("other", 5, json!({ "created_by": "x" })),
                ]
                .into_iter()
                .collect(),
            ),
            ..Board::default()
        };
        let (own, elsewhere) = created(&board, &plan.1);
        assert_eq!(
            own.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["first", "later"]
        );
        assert!(elsewhere.is_empty());
        // A group task's count only in its group's projects: none here.
        let group = made(
            "plan",
            1,
            json!({ "project_id": null, "group_name": "Shop" }),
        );
        assert!(model::is_group_task(&group.1));
        let (own, elsewhere) = created(&board, &group.1);
        assert_eq!((own.len(), elsewhere.len()), (0, 2));
    }
}
