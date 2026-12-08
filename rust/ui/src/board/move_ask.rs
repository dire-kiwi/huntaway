//! What a move asks before it's made (board/ConfirmDone.tsx's `UnmergedModal` and `ClosingModal`, ConfirmTodos.tsx's
//! `UnfinishedModal`): Done with work that isn't merged, closing a task others merge into or land after, and leaving
//! In progress with the agent's todo list unfinished. A board's moves ([`super::moves`]), the assistant's suggestions and
//! a task's details ask them.

use std::rc::Rc;

use gpui::{AnyElement, App, IntoElement, ParentElement, Styled, div, px};
use huntaway_client::board::Board;
use huntaway_protocol::domain::{Status, Task, TaskKind, TodoStatus};
use huntaway_widgets::controls::Button;
use huntaway_widgets::modal::{Modal, modal_footer};
use huntaway_widgets::text::TextStyles as _;
use huntaway_widgets::theme::{self, alpha, tw};

use super::merge_badges::{key_of, reaching};
use crate::model::HTask;
use crate::settings::parts::Rich;

#[derive(Clone)]
pub enum Asking {
    /// Done, with work that isn't merged (`UnmergedModal`).
    Unmerged {
        incoming: Vec<HTask>,
        levels: Vec<HTask>,
    },
    /// Closed as `as_` ("won't fix") with tasks merging into it or landing after it (`ClosingModal`).
    Closing {
        as_: &'static str,
        incoming: Vec<HTask>,
        levels: Vec<HTask>,
    },
    /// Moved to `to` with the items of its todo list that aren't done, and whether each is being done
    /// (`UnfinishedModal`).
    Todos {
        to: Status,
        items: Vec<(bool, String)>,
    },
}

/// "HA-3", "HA-3 and HA-4", "HA-3, HA-4 and HA-5" (`keyList`).
pub fn key_list(board: &Board, tasks: &[HTask]) -> String {
    let keys: Vec<String> = tasks.iter().map(|t| key_of(board, t)).collect();
    match keys.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

/// The items of `task`'s todo list that aren't done, where moving it to `to` asks about them (`heldTodos`).
pub fn held_todos(task: &Task, to: Status) -> Vec<(bool, String)> {
    if task.status != Status::InProgress
        || matches!(to, Status::InProgress | Status::NeedsAttention)
    {
        return vec![];
    }
    task.todos
        .iter()
        .filter(|t| t.status != TodoStatus::Completed)
        .map(|t| (t.status == TodoStatus::InProgress, t.text.clone()))
        .collect()
}

/// The open tasks whose work goes to `task`, and the open stack levels on it (`openIncomingNow`, `openLevelsNow`).
pub fn left_behind(board: &Board, task: &HTask) -> (Vec<HTask>, Vec<HTask>) {
    let levels = crate::stacks::open_levels(board, &task.host_id, &task.id);
    (
        reaching(board, &task.id),
        levels.into_iter().cloned().collect(),
    )
}

/// Whether a move of `task` to Done asks its host if its work is merged (`tasks.unmerged`).
pub fn checks_unmerged(task: &Task) -> bool {
    task.status != Status::Done
        && task.kind == TaskKind::Task
        && task.project_id.is_some()
        && task.task_type.is_none()
}

/// The dialog that asks `ask` of moving `task`, `answer`ed whether to go ahead.
pub fn dialog(
    task: &HTask,
    ask: &Asking,
    board: &Board,
    answer: impl Fn(bool, &mut App) + 'static,
) -> AnyElement {
    let project = crate::task::model::project_of(board, &task.host_id, task);
    let base = task
        .base_branch
        .clone()
        .filter(|b| !b.is_empty())
        .or_else(|| project.and_then(|p| p.base_branch.clone().filter(|b| !b.is_empty())))
        .unwrap_or_else(|| "its base branch".into());
    let named = |rest: String| {
        div()
            .child(
                Rich::new()
                    .sans(&format!("{} {}", task.key, task.title), theme::fg())
                    .sans(&rest, theme::muted())
                    .build(),
            )
            .into_any_element()
    };
    let amber = |text: String| {
        div()
            .text_color(alpha(tw::amber_200(), 0.9))
            .child(huntaway_a11y::text(text))
            .into_any_element()
    };
    let muted = |text: String| {
        div()
            .text_color(theme::muted())
            .child(huntaway_a11y::text(text))
            .into_any_element()
    };
    let (title, confirm, body): (String, String, Vec<AnyElement>) = match ask {
        Asking::Unmerged { incoming, levels } => {
            let pr = task
                .pr_url
                .as_deref()
                .map(|u| {
                    format!(
                        " (its pull request {} isn't merged)",
                        huntaway_widgets::links::pr_label(u)
                    )
                })
                .unwrap_or_default();
            let mut body = vec![named(format!(
                " has work that isn't merged into {base}{pr}. Moving it to Done doesn't merge it: Ready for merge has its agent do that. Its branch and worktree are kept."
            ))];
            if !incoming.is_empty() {
                let one = incoming.len() == 1;
                body.push(amber(format!(
                    "{} {} into it: {} into {base} instead.",
                    key_list(board, incoming),
                    if one { "merges" } else { "merge" },
                    if one { "it merges" } else { "they merge" }
                )));
            }
            if !levels.is_empty() {
                let one = levels.len() == 1;
                body.push(amber(format!(
                    "{} {} after it: the board restacks {} onto {base} as if it were merged, without its commits.",
                    key_list(board, levels),
                    if one { "lands" } else { "land" },
                    if one { "it" } else { "them" }
                )));
            }
            (
                "Move to Done without merging?".into(),
                "Move to Done".into(),
                body,
            )
        }
        Asking::Closing {
            as_,
            incoming,
            levels,
        } => {
            let mut body = vec![named(" is closed without being merged.".into())];
            for (list, (one_verb, verb, how)) in [
                (incoming, ("merges", "merge", "into it")),
                (levels, ("lands", "land", "after it")),
            ] {
                if list.is_empty() {
                    continue;
                }
                let one = list.len() == 1;
                body.push(amber(format!(
                    "{} {} {how}: {}, and you'll be asked where {} now (where it was going, one of them in its place, or closed too).",
                    key_list(board, list),
                    if one { one_verb } else { verb },
                    if one { "its merge waits" } else { "their merges wait" },
                    if one { "it goes" } else { "they go" }
                )));
            }
            (
                format!("Complete as {as_}?"),
                format!("Complete as {as_}"),
                body,
            )
        }
        Asking::Todos { to, items } => {
            let one = items.len() == 1;
            let list = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(items.iter().map(|(doing, text)| {
                    let (mark, color) = if *doing {
                        ("◐", theme::fg())
                    } else {
                        ("○", theme::muted())
                    };
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().text_color(color).child(huntaway_a11y::text(mark)))
                        .child(div().min_w_0().child(huntaway_a11y::text(text.clone())))
                }));
            let body = vec![
                named(format!(
                    " stays In progress until its agent's todo list is complete. {} done:",
                    if one {
                        "This item isn't".to_owned()
                    } else {
                        format!("These {} items aren't", items.len())
                    }
                )),
                list.into_any_element(),
                muted(format!(
                    "Its agent can finish {}. You can move it to {} anyway.",
                    if one {
                        "it, or drop it from its list if it no longer applies"
                    } else {
                        "them, or drop them from its list if they no longer apply"
                    },
                    crate::model::status_label(*to)
                )),
            ];
            (
                "The todo list isn't complete".into(),
                "Move anyway".into(),
                body,
            )
        }
    };
    let answer = Rc::new(answer);
    let (close, submit, no, yes) = (answer.clone(), answer.clone(), answer.clone(), answer);
    Modal::new("move-ask", huntaway_a11y::text(title), move |_, cx| {
        close(false, cx)
    })
    .max_width(448.)
    .on_submit(move |_, cx| submit(true, cx))
    .child(
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .text_px(13.)
            .line_height(px(19.5))
            .children(body)
            .child(
                modal_footer().child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            Button::new("move-ask-cancel")
                                .ghost()
                                .label("Cancel")
                                .on_click(move |_, _, cx| no(false, cx)),
                        )
                        .child(
                            Button::new("move-ask-go")
                                .primary()
                                .label(confirm)
                                .on_click(move |_, _, cx| yes(true, cx)),
                        ),
                ),
            ),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use huntaway_protocol::domain::Status;
    use serde_json::json;

    use super::*;
    use crate::extras::tests::task;

    #[test]
    fn an_unfinished_todo_list_holds_a_task_in_progress() {
        let t = task("a", 1, "in_progress", None);
        let mut v = serde_json::to_value(&*t.item).unwrap();
        v["todos"] = json!([
            { "text": "Read it", "status": "completed" },
            { "text": "Write it", "status": "in_progress" },
            { "text": "Check it", "status": "pending" },
        ]);
        let with = |status: &str| {
            let mut v = v.clone();
            v["status"] = json!(status);
            serde_json::from_value::<Task>(v).unwrap()
        };
        let t = with("in_progress");
        assert_eq!(
            held_todos(&t, Status::InReview),
            [
                (true, "Write it".to_owned()),
                (false, "Check it".to_owned())
            ]
        );
        // Not where its agent still has it, nor from another column.
        assert!(held_todos(&t, Status::NeedsAttention).is_empty());
        assert!(held_todos(&t, Status::InProgress).is_empty());
        assert!(held_todos(&with("todo"), Status::Done).is_empty());
    }
}
