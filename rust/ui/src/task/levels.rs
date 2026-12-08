//! A task's sections on its stack (board/stackSections.tsx): the task it lands after (`StackedOnSection`, "Stacked on"
//! for a level in a stack on GitHub) and the levels that land after it (`LevelsSection`), each with the choice of where
//! they go once that task is closed without being merged or deleted (merges.rs' `held_choice`).

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::*, px};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::board::{Board, HostItem};
use huntaway_protocol::domain::{Project, Status, Task, TaskRestack};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use huntaway_widgets::{Icon, icon};

use super::TaskView;
use super::merges::{linked_row, small_faint};
use super::section::section;
use crate::board::merge_badges::{is_merged, key_of, status_word};
use crate::stacks::stacked_below_id;

/// Where a stack level stands (`StackState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    None,
    Open,
    Restack,
    Conflict,
    Merged,
    Closed,
    Deleted,
}

/// `useStackState`.
fn state(task: &Task, board: &Board) -> State {
    let open = task.status != Status::Done;
    match task.restack {
        Some(TaskRestack::Due) if open => return State::Restack,
        Some(TaskRestack::Conflict) if open => return State::Conflict,
        _ => {}
    }
    let Some(id) = stacked_below_id(task) else {
        return State::None;
    };
    match board.tasks.get(id) {
        None => State::Deleted,
        Some(b) if is_merged(b) => State::Merged,
        Some(b) if b.status == Status::Done => State::Closed,
        Some(_) => State::Open,
    }
}

/// The task below that holds its merge: closed without being merged, or deleted.
pub(super) fn held_by(task: &Task, board: &Board) -> Option<String> {
    if !matches!(state(task, board), State::Closed | State::Deleted) {
        return None;
    }
    stacked_below_id(task).map(str::to_owned)
}

/// The stack's page on GitHub, for a level in one with a pull request there (`githubStackUrl`).
fn github_stack_url(t: &Task) -> Option<String> {
    let stack = t.github_stack?;
    let (repo, rest) = t.pr_url.as_deref()?.split_once("/pull/")?;
    let path = repo.strip_prefix("https://")?;
    (path.split('/').count() == 3
        && path.split('/').all(|p| !p.is_empty())
        && rest.starts_with(|c: char| c.is_ascii_digit()))
    .then(|| format!("{repo}/stack/{stack}"))
}

/// How landing after the task below stands, in words.
fn words(task: &Task, st: State, base: &str) -> Option<String> {
    let github = task.github_stack.is_some();
    let by = if github { "GitHub" } else { "the board" };
    Some(match st {
        State::Open if task.status == Status::ReadyForMerge => format!(
            "Its merge waits for that one to be merged. Then {by} restacks it onto where that went, and it merges there."
        ),
        State::Open if github => "Its pull request is in a stack on GitHub with that task's. It merges after that one: GitHub then restacks it onto where that went.".into(),
        State::Open => "Its pull request targets that task's branch, as an ordinary pull request (GitHub doesn't know they're related). It merges after that one: the board then restacks it onto where that went.".into(),
        State::Restack => format!("That one is merged: {by} is restacking this onto where it went."),
        State::Conflict => "That one is merged, but the board couldn't restack this onto where it went: its agent is asked to. Its merge waits until then.".into(),
        State::Merged if task.status != Status::Done => format!(
            "That one is merged, so this goes where it went ({}).",
            task.base_branch.as_deref().filter(|b| !b.is_empty()).unwrap_or(base)
        ),
        _ => return None,
    })
}

/// The levels on a task, done ones too, in number order (`useLevels`).
fn levels_of(board: &Board, task: &HostItem<Task>) -> Vec<HostItem<Task>> {
    let mut v: Vec<HostItem<Task>> = board
        .tasks
        .values()
        .filter(|t| t.host_id == task.host_id && stacked_below_id(t) == Some(task.id.as_str()))
        .cloned()
        .collect();
    v.sort_by_key(|t| t.number);
    v
}

/// Who restacks the levels once the task is merged.
fn restacked_by(github: usize, all: usize) -> &'static str {
    if github == 0 {
        ", by the board"
    } else if github == all {
        ", by GitHub (they're in a stack there with it)"
    } else {
        ", by GitHub for those stacked on it there and by the board for the others"
    }
}

impl TaskView {
    pub(super) fn stacked_on_section(
        &self,
        task: &HostItem<Task>,
        board: &Board,
        project: Option<&Project>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let below_id = stacked_below_id(task)?.to_owned();
        let st = state(task, board);
        let base = project
            .and_then(|p| p.base_branch.as_deref())
            .filter(|b| !b.is_empty())
            .unwrap_or("the base branch");
        let below: AnyElement = match board.tasks.get(&below_id) {
            Some(b) => {
                let (router, id) = (self.router.clone(), b.id.clone());
                div()
                    .id("stacked-on-below")
                    .group("stacked-on")
                    .flex()
                    .items_baseline()
                    .gap(px(4.))
                    .cursor_pointer()
                    .on_click(move |_, _, _| {
                        if let Some(r) = &router {
                            r.open_task(&id, None, false);
                        }
                    })
                    .child(
                        div()
                            .flex_none()
                            .mono()
                            .text_px(11.5)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(key_of(board, b))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_color(theme::fg())
                            .group_hover("stacked-on", |s| s.underline())
                            .child(huntaway_a11y::text(b.title.clone())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(format!("({})", status_word(b)))),
                    )
                    .a11y(Node::new(Role::Button))
                    .into_any_element()
            }
            None => huntaway_a11y::text("A task that's since been deleted.").into_any_element(),
        };
        let open = task.status != Status::Done;
        let stack = github_stack_url(task).filter(|_| open).map(|url| {
            let label = format!("Stack #{} on GitHub", task.github_stack.unwrap_or_default());
            huntaway_widgets::links::link("github-stack", url.into())
                .flex()
                .items_center()
                .gap(px(4.))
                .text_px(12.)
                .line_height(px(18.))
                .text_color(theme::muted())
                .hover(|s| s.underline())
                .child(icon(Icon::Layers, 11., theme::muted()))
                .child(huntaway_a11y::text(label))
        });
        let held = held_by(task, board)
            .filter(|_| open)
            .and_then(|id| self.held_choice(&task.host_id, &id, board, project, true, cx));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_px(12.5)
                    .line_height(px(18.75))
                    .text_color(theme::muted())
                    .child(below),
            )
            .children(words(task, st, base).map(small_faint))
            .children(stack)
            .children(held);
        // `stackedOnTitle`.
        let title = if task.github_stack.is_some() {
            "Stacked on"
        } else {
            "Lands after"
        };
        Some(section(title, None, Some(body.into_any_element())).into_any_element())
    }

    pub(super) fn levels_section(
        &self,
        task: &HostItem<Task>,
        board: &Board,
        project: Option<&Project>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let levels = levels_of(board, task);
        if levels.is_empty() {
            return None;
        }
        let github = levels.iter().filter(|t| t.github_stack.is_some()).count();
        let rows = levels.iter().map(|t| {
            let mark = if t.github_stack.is_some() {
                Icon::Layers
            } else {
                Icon::ArrowUpFromLine
            };
            let note = match t.restack {
                Some(TaskRestack::Due) => Some("restacking"),
                Some(TaskRestack::Conflict) => Some("restack conflict"),
                None => None,
            };
            linked_row(
                self.router.clone(),
                board,
                t,
                Some(mark),
                note.filter(|_| t.status != Status::Done),
            )
        });
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().flex().flex_col().gap(px(2.)).children(rows));
        if task.status != Status::Done && levels.iter().any(|t| t.status != Status::Done) {
            body = body.child(small_faint(format!(
                "They land after this task: once it's merged, they're restacked onto where it went{}.",
                restacked_by(github, levels.len())
            )));
        }
        if task.status == Status::Done && !is_merged(task) {
            body =
                body.children(self.held_choice(&task.host_id, &task.id, board, project, true, cx));
        }
        // `levelsTitle`.
        let title = if github == levels.len() {
            "Stacked on this"
        } else {
            "Landing after this"
        };
        Some(section(title, None, Some(body.into_any_element())).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::extras::tests::task;

    fn with(patch: Value) -> Task {
        let mut v = serde_json::to_value(&*task("b", 2, "in_review", Some("a")).item).unwrap();
        for (k, x) in patch.as_object().unwrap() {
            v[k] = x.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    fn board(below: Option<(&str, Option<&str>)>) -> Board {
        let mut b = Board::default();
        if let Some((status, resolution)) = below {
            let mut v = serde_json::to_value(&*task("a", 1, status, None).item).unwrap();
            v["resolution"] = json!(resolution);
            let mut t = task("a", 1, status, None);
            t.item = std::sync::Arc::new(serde_json::from_value(v).unwrap());
            b.tasks = std::sync::Arc::new([("a".to_owned(), t)].into_iter().collect());
        }
        b
    }

    #[test]
    fn says_where_a_level_stands() {
        let t = with(json!({}));
        let closed = board(Some(("done", Some("wont_fix"))));
        assert_eq!(state(&t, &board(Some(("in_review", None)))), State::Open);
        assert_eq!(state(&t, &board(Some(("done", None)))), State::Merged);
        assert_eq!(state(&t, &closed), State::Closed);
        assert_eq!(state(&t, &board(None)), State::Deleted);
        assert_eq!(held_by(&t, &closed).as_deref(), Some("a"));
        assert_eq!(held_by(&t, &board(Some(("done", None)))), None);
        // Being restacked, it isn't held, unless it's done.
        let due = with(json!({ "restack": "due" }));
        assert_eq!(state(&due, &closed), State::Restack);
        let done = with(json!({ "restack": "due", "status": "done" }));
        assert_eq!(state(&done, &closed), State::Closed);
    }

    #[test]
    fn links_a_stack_on_github() {
        let url = |pr: &str| github_stack_url(&with(json!({ "github_stack": 4, "pr_url": pr })));
        assert_eq!(
            url("https://github.com/o/r/pull/12").as_deref(),
            Some("https://github.com/o/r/stack/4")
        );
        assert_eq!(url("https://github.com/o/pull/12"), None);
        assert_eq!(url("https://github.com/o/r/pull/x"), None);
        assert_eq!(
            github_stack_url(&with(json!({ "pr_url": "https://github.com/o/r/pull/1" }))),
            None
        );
    }
}
