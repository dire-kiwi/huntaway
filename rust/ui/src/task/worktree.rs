//! A task's worktree in its details (details/Details.tsx' Worktree section): its state, branch, base and path, what it
//! starts from (StartFromRow.tsx, API 96) and what there is to merge, setting it up, and tearing it down
//! (Modals.tsx' `TeardownModal`).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Context, IntoElement, ParentElement, Styled, Window, div,
    prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::board::{Board, HostItem};
use huntaway_protocol::domain::{Project, StartFrom, Task, WorktreeState};
use huntaway_widgets::break_all::break_all;
use huntaway_widgets::controls::{Button, Toggle};
use huntaway_widgets::modal::ConfirmModal;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::TaskView;
use super::fields::Part;
use super::model;
use super::section::{error, note, row, section};
use crate::board::reads::{MergeWorkMark, marks_merge_work};
use crate::settings::parts::Rich;

/// What a task's `start_from` says, as it's typed: another task's key, a branch, `#12` (or a pull request's URL) or a
/// commit (`startFromText`). `number` is another task's, while it's on the board.
fn start_from_text(
    start: Option<&StartFrom>,
    number: impl Fn(&str) -> Option<i64>,
    project_key: Option<&str>,
) -> Option<String> {
    Some(match start? {
        StartFrom::Branch { branch } => branch.clone(),
        StartFrom::Task { task_id } => match number(task_id) {
            Some(n) => format!("{}-{n}", project_key.unwrap_or("T")),
            None => "a deleted task".into(),
        },
        StartFrom::PullRequest {
            number,
            repo: Some(repo),
        } => format!("https://github.com/{repo}/pull/{number}"),
        StartFrom::PullRequest { number, repo: None } => format!("#{number}"),
        StartFrom::Commit { commit } => commit.clone(),
    })
}

/// How the row of what a task starts from is shown.
#[derive(Debug, PartialEq, Eq)]
enum StartRow {
    /// Until the branch is made (a setup that failed before then can be tried again from elsewhere): to set.
    Edit,
    /// Then what it started from, if anything.
    Fixed,
    /// None for a thread under a task.
    Hidden,
}

fn start_row(task: &Task) -> StartRow {
    if task.parent_id.is_some() {
        StartRow::Hidden
    } else if task.branch.as_deref().is_some_and(|b| !b.is_empty())
        || !matches!(
            task.worktree_state,
            WorktreeState::None | WorktreeState::Error
        )
    {
        StartRow::Fixed
    } else {
        StartRow::Edit
    }
}

impl TaskView {
    /// What the task's worktree starts from (`StartFromRow`).
    fn start_from_row(
        &mut self,
        task: &HostItem<Task>,
        project: Option<&Project>,
        board: &Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let text = start_from_text(
            task.start_from.as_ref(),
            |id| board.tasks.get(id).map(|t| t.number),
            project.map(|p| p.key.as_str()),
        );
        match start_row(task) {
            StartRow::Hidden => None,
            StartRow::Fixed => text.map(|t| {
                row(
                    "Started from",
                    div().mono().text_px(11.5).child(break_all(t, 0.)),
                )
                .into_any_element()
            }),
            StartRow::Edit => {
                let base = [
                    task.base_branch.as_deref(),
                    project.and_then(|p| p.base_branch.as_deref()),
                ];
                let base = base.into_iter().flatten().find(|b| !b.is_empty());
                let field = self.details.field_mut(Part::Start);
                let placeholder = format!(
                    "{}, or a task, branch, #PR or commit",
                    base.unwrap_or("the base branch")
                );
                field
                    .input
                    .update(cx, |i, cx| i.set_placeholder(placeholder, cx));
                field.follow(&task.id, &text.unwrap_or_default(), window, cx);
                Some(row("Starts from", field.input.clone()).into_any_element())
            }
        }
    }

    /// The task's worktree: its state, branch, base and path, and setting it up or tearing it down.
    pub(super) fn worktree_section(
        &mut self,
        task: &HostItem<Task>,
        project: Option<&Project>,
        board: &Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity();
        let body: AnyElement = if !task.use_worktree && task.worktree_state == WorktreeState::None {
            let t = task.clone();
            let this = this.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(note("Runs directly in the project repository."))
                .when(project.is_some_and(|p| p.is_git), |d| {
                    d.child(
                        Toggle::new("use-worktree", false, "Use a worktree").on_change(
                            move |on, _, cx| {
                                this.update(cx, |v, cx| {
                                    v.change(
                                        &t,
                                        "worktree",
                                        json!({ "use_worktree": on }),
                                        false,
                                        cx,
                                    )
                                })
                            },
                        ),
                    )
                })
                .into_any_element()
        } else {
            let state = match task.worktree_state {
                WorktreeState::None if task.branch.is_some() => {
                    "removed (set up again on the next run)".to_string()
                }
                WorktreeState::None => "not created (created on first run)".to_string(),
                s => s.as_str().replace('_', " "),
            };
            let color: gpui::Hsla = match task.worktree_state {
                WorktreeState::Ready => tw::emerald_300().into(),
                WorktreeState::Error => tw::red_300().into(),
                WorktreeState::SettingUp | WorktreeState::TearingDown => {
                    theme::status(huntaway_widgets::Status::InProgress).into()
                }
                WorktreeState::None => theme::muted().into(),
            };
            let busy = self.details.worktree_busy || task.running;
            let mut col = div().flex().flex_col().gap(px(4.)).child(row(
                "State",
                div().text_color(color).child(huntaway_a11y::text(state)),
            ));
            if let Some(b) = &task.branch {
                col = col.child(row(
                    "Branch",
                    div()
                        .relative()
                        .mono()
                        .text_px(11.5)
                        // `inline mr-1`: a long branch's next lines start under it.
                        .child(div().absolute().top(px(4.)).left_0().child(icon(
                            Icon::GitBranch,
                            11.,
                            theme::muted(),
                        )))
                        .child(break_all(b.clone(), 15.)),
                ));
            }
            // HE-51: what there is to merge, while it's in review.
            if marks_merge_work(task) {
                col = col.child(row(
                    "To merge",
                    MergeWorkMark {
                        task: task.clone(),
                        client: Some(self.client.clone()),
                        line: true,
                    },
                ));
            }
            if let Some(b) = task.base_branch.as_ref().filter(|b| !b.is_empty()) {
                col = col.child(row(
                    "Base",
                    div()
                        .mono()
                        .text_px(11.5)
                        .child(huntaway_a11y::text(b.clone())),
                ));
            }
            col = col.children(self.start_from_row(task, project, board, window, cx));
            if let Some(p) = &task.worktree_path {
                let path = p.clone();
                col = col.child(row(
                    "Path",
                    div()
                        .flex()
                        .items_start()
                        .gap(px(4.))
                        .mono()
                        .text_px(11.)
                        .line_height(px(16.5))
                        .child(div().min_w_0().child(break_all(p.clone(), 0.)))
                        .child(
                            div()
                                .id("copy-path")
                                .flex_none()
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme::fg()))
                                .tooltip(huntaway_widgets::tooltip::text("Copy path"))
                                .child(icon(Icon::Copy, 11., theme::faint()))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        path.clone(),
                                    ))
                                })
                                .a11y(Node::new(Role::Button).title("Copy path")),
                        ),
                ));
            }
            if let Some(e) = &task.worktree_error {
                col = col.child(error(e.clone()).mono().text_px(11.));
            }
            let mut buttons = div().flex().flex_wrap().gap(px(8.)).pt(px(8.));
            if task.worktree_state != WorktreeState::Ready {
                let this = this.clone();
                let t = task.clone();
                buttons = buttons.child(
                    Button::new("setup-worktree")
                        .small()
                        .disabled(busy)
                        .when(self.details.worktree_busy, |b| {
                            b.child(huntaway_widgets::loading::spinner(12., theme::fg()))
                        })
                        .label("Set up")
                        .on_click(move |_, _, cx| {
                            this.update(cx, |v, cx| {
                                v.details.worktree_busy = true;
                                v.details.errs.remove("worktree");
                                v.mutate(
                                    &t.host_id,
                                    "git.setupWorktree",
                                    json!({ "id": t.id }),
                                    cx,
                                    |v, r, _| {
                                        v.details.worktree_busy = false;
                                        if let Err(Some(why)) = r {
                                            v.details.errs.insert("worktree", why);
                                        }
                                    },
                                )
                            })
                        }),
                );
            }
            if task.worktree_state == WorktreeState::Ready {
                let this = this.clone();
                let t = task.clone();
                buttons = buttons.child(
                    Button::new("teardown-worktree")
                        .small()
                        .disabled(busy)
                        .label("Tear down…")
                        .on_click(move |_, _, cx| this.update(cx, |v, cx| v.ask_teardown(&t, cx))),
                );
            }
            if task.worktree_state == WorktreeState::None {
                let this = this.clone();
                let t = task.clone();
                buttons = buttons.child(
                    Button::new("no-worktree")
                        .small()
                        .ghost()
                        .label("Don't use a worktree")
                        .on_click(move |_, _, cx| {
                            this.update(cx, |v, cx| {
                                v.change(
                                    &t,
                                    "worktree",
                                    json!({ "use_worktree": false }),
                                    false,
                                    cx,
                                )
                            })
                        }),
                );
            }
            col.child(buttons).into_any_element()
        };
        let body = div().child(body).children(self.part_error("worktree"));
        section("Worktree", None, Some(body.into_any_element())).into_any_element()
    }

    fn ask_teardown(&mut self, task: &HostItem<Task>, cx: &mut Context<Self>) {
        let close = cx.entity();
        let t = task.clone();
        let client = self.client.clone();
        let branch = task.branch.clone().unwrap_or_default();
        let (force, delete_branch) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let (forced, deleted) = (force.clone(), delete_branch.clone());
        let modal = cx.new(|_| {
            ConfirmModal::new(
                "Tear down worktree",
                vec![],
                "Tear down",
                move |window, cx| {
                    let client = client.clone();
                    let t = t.clone();
                    let payload = json!({
                        "id": t.id,
                        "force": forced.get(),
                        "delete_branch": deleted.get(),
                    });
                    window.spawn(cx, async move |_| {
                        client
                            .mutate(&t.host_id, "git.teardownWorktree", payload)
                            .await
                            .map(|_| ())
                            .map_err(|e| model::error_text(&e).unwrap_or_default())
                    })
                },
                move |_, cx| {
                    close.update(cx, |v, cx| {
                        v.details.confirm = None;
                        cx.notify();
                    })
                },
            )
            .paragraphs(move |_| {
                vec![
                    div()
                        .child(
                            Rich::new()
                                .sans("Runs the project's teardown script, then removes the worktree directory. The branch ", theme::muted())
                                .mono(&branch, theme::fg())
                                .sans(" is kept unless you delete it, so the agent can pick up where it left off later.", theme::muted())
                                .build(),
                        )
                        .into_any_element(),
                ]
            })
            .toggle("Discard uncommitted changes", force)
            .toggle("Also delete the branch", delete_branch)
            .danger()
            .wide(512.)
        });
        self.details.confirm = Some(modal);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::extras::tests::task;

    #[test]
    fn says_what_it_starts_from_as_its_typed() {
        let text = |v: Value| {
            let start: StartFrom = serde_json::from_value(v).unwrap();
            start_from_text(Some(&start), |id| (id == "a").then_some(7), Some("SHOP")).unwrap()
        };
        assert_eq!(text(json!({ "type": "branch", "branch": "next" })), "next");
        assert_eq!(text(json!({ "type": "task", "task_id": "a" })), "SHOP-7");
        assert_eq!(
            text(json!({ "type": "task", "task_id": "gone" })),
            "a deleted task"
        );
        assert_eq!(text(json!({ "type": "pull_request", "number": 12 })), "#12");
        assert_eq!(
            text(json!({ "type": "pull_request", "number": 12, "repo": "o/r" })),
            "https://github.com/o/r/pull/12"
        );
        assert_eq!(
            text(json!({ "type": "commit", "commit": "abc1234" })),
            "abc1234"
        );
        assert_eq!(start_from_text(None, |_| None, Some("SHOP")), None);
        let start = StartFrom::Task {
            task_id: "a".into(),
        };
        assert_eq!(
            start_from_text(Some(&start), |_| Some(7), None).as_deref(),
            Some("T-7")
        );
    }

    #[test]
    fn its_fixed_once_its_branch_is_made() {
        let at = |patch: Value| {
            let mut v = serde_json::to_value(&*task("a", 1, "todo", None).item).unwrap();
            for (k, x) in patch.as_object().unwrap() {
                v[k] = x.clone();
            }
            start_row(&serde_json::from_value(v).unwrap())
        };
        let of =
            |state: &str, branch: Value| at(json!({ "worktree_state": state, "branch": branch }));
        assert_eq!(of("none", Value::Null), StartRow::Edit);
        assert_eq!(of("error", Value::Null), StartRow::Edit);
        assert_eq!(of("setting_up", Value::Null), StartRow::Fixed);
        assert_eq!(of("ready", json!("ia/a")), StartRow::Fixed);
        // Torn down, its branch kept.
        assert_eq!(of("none", json!("ia/a")), StartRow::Fixed);
        assert_eq!(at(json!({ "parent_id": "b" })), StartRow::Hidden);
    }
}
