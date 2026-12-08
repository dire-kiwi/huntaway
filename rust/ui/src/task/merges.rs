//! A task's sections of where its work goes (HE-141): the tasks made from the same prompt (details/TaskLists.tsx's
//! `FanoutSection`), what its work merges into and the tasks merging into it (board/MergesInto.tsx's
//! `MergesIntoSection`, `IncomingSection`), and the choice its merge waits on once the task it merges into is closed
//! without being merged or deleted (`HeldChoice`, over the thread too: `WithHeldChoice`). The card's badges of the
//! same are board::merge_badges.

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::board::{Board, HostItem};
use huntaway_protocol::domain::{Project, Status, Task, TaskKind};
use huntaway_widgets::controls::Button;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::status::status_icon;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use super::TaskView;
use super::model::{self, facts};
use super::section::{error, section};
use crate::board::merge_badges::{
    Target, fanout, harness_labels, incoming, is_merged, key_of, reaching, status_word,
    target_state,
};
use crate::board::move_ask::key_list;
use crate::board::reads::{st_attention, st_done};

/// What the sections keep between frames, by task: the one picked to take a closed task's place, a choice being
/// made, and why a change failed.
#[derive(Default)]
struct Kept {
    heir: String,
    busy: bool,
    err: Option<String>,
}

thread_local! {
    static KEPT: RefCell<HashMap<String, Kept>> = RefCell::new(HashMap::new());
}

fn kept<R>(id: &str, f: impl FnOnce(&mut Kept) -> R) -> R {
    KEPT.with(|k| f(k.borrow_mut().entry(id.to_owned()).or_default()))
}

/// `selectClass`: `h-7 w-full rounded-md border border-line bg-panel px-2 text-[12px] text-muted`.
pub(super) fn select_frame(s: Select) -> Select {
    s.h(px(28.))
        .w_full()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::panel())
        .px(px(8.))
        .text_px(12.)
        .text_color(theme::muted())
}

/// A task in a list of them that opens it (`LinkedTaskRow`), with `mark` (a level's icon) before "merged" and `note`
/// after it.
pub(super) fn linked_row(
    router: Option<huntaway_client::route::Router>,
    board: &Board,
    t: &HostItem<Task>,
    mark: Option<Icon>,
    note: Option<&'static str>,
) -> AnyElement {
    let id = t.id.clone();
    let group = SharedString::from(format!("linked-row-{}", t.id));
    div()
        .id(SharedString::from(format!("linked-{}", t.id)))
        .group(group.clone())
        .flex()
        .w_full()
        .items_center()
        .gap(px(8.))
        .rounded(px(6.))
        .px(px(4.))
        .py(px(4.))
        .text_px(12.5)
        .cursor_pointer()
        .hover(|s| s.bg(theme::white(0.03)))
        .on_click(move |_, _, _| {
            if let Some(r) = &router {
                r.open_task(&id, None, false);
            }
        })
        .child(status_icon(crate::model::ws(t.status), 13))
        .child(
            div()
                .flex_none()
                .mono()
                .text_px(11.5)
                .text_color(theme::faint())
                .child(huntaway_a11y::text(key_of(board, t))),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_color(theme::muted())
                .group_hover(group, |s| s.text_color(theme::fg()))
                .child(huntaway_a11y::text(t.title.clone())),
        )
        .children(mark.map(|i| icon(i, 11., theme::faint())))
        .when(is_merged(t), |d| {
            d.child(
                div()
                    .flex_none()
                    .text_px(11.)
                    .text_color(st_done())
                    .child(huntaway_a11y::text("merged")),
            )
        })
        .children(note.map(|n| {
            div()
                .flex_none()
                .text_px(11.)
                .text_color(theme::faint())
                .child(huntaway_a11y::text(n))
        }))
        .a11y(Node::new(Role::Button).title(status_word(t)))
        .into_any_element()
}

impl TaskView {
    /// `FanoutSection`: the tasks made from the same prompt, each to open, and the compare view.
    pub(crate) fn fanout_section(
        &self,
        task: &HostItem<Task>,
        board: &Board,
    ) -> Option<AnyElement> {
        let tasks = fanout(board, task);
        if tasks.len() < 2 {
            return None;
        }
        let labels = harness_labels(board, &tasks);
        let (router, id) = (self.router.clone(), task.id.clone());
        let right = div()
            .id("compare-all")
            .flex()
            .items_center()
            .gap(px(4.))
            .text_px(11.5)
            .text_color(theme::faint())
            .cursor_pointer()
            .hover(|s| s.text_color(theme::fg()))
            .on_click(move |_, _, _| {
                if let Some(r) = &router {
                    r.open_compare(&id);
                }
            })
            .child(icon(Icon::GitCompareArrows, 12., theme::faint()))
            .child(huntaway_a11y::text(format!("Compare all {}", tasks.len())))
            .a11y(Node::new(Role::Button).title("Compare their work side by side, and pick one"))
            .into_any_element();
        let mut list = div().flex().flex_col().gap(px(2.)).mx(px(-4.));
        for (t, label) in tasks.iter().zip(labels) {
            let (router, id) = (self.router.clone(), t.id.clone());
            list = list.child(
                div()
                    .id(SharedString::from(format!("fanout-row-{}", t.id)))
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(4.))
                    .px(px(4.))
                    .py(px(4.))
                    .text_px(12.5)
                    .cursor_pointer()
                    .when(t.id == task.id, |d| d.bg(theme::raised()))
                    .hover(|s| s.bg(theme::raised()))
                    .on_click(move |_, _, _| {
                        if let Some(r) = &router {
                            r.open_task(&id, None, false);
                        }
                    })
                    .child(status_icon(crate::model::ws(t.status), 14))
                    .child(
                        div()
                            .flex_none()
                            .mono()
                            .text_px(11.)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(key_of(board, t))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text(label)),
                    )
                    .children(super::lists::run_mark(t))
                    .children(crate::model::cost(t.cost_usd).map(|c| {
                        div()
                            .flex_none()
                            .text_px(11.)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(c))
                    }))
                    .a11y(Node::new(Role::Button).title(t.title.clone())),
            );
        }
        Some(section("Same prompt", Some(right), Some(list.into_any_element())).into_any_element())
    }

    /// "Merges into" (`MergesIntoSection`), "Merging into this" (`IncomingSection`), and a stack level's "Stacked on" and
    /// the levels on it (task::levels), where the task has them. `set`: only with what it merges into picked (beside
    /// the thread, where nothing is there to pick it for).
    pub(crate) fn merges_sections(
        &self,
        task: &HostItem<Task>,
        board: &Board,
        set: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = vec![];
        let project = model::project_of(board, &task.host_id, task).map(|p| (*p.item).clone());
        // A stack level that's merging or done says where it goes under "Stacked on" (or "Lands after") instead.
        let by_stack = crate::stacks::stacked_below_id(task).is_some()
            && (task.merging || task.status == Status::Done);
        if facts(task).show_merges_into && !by_stack && (!set || task.merges_into.is_some()) {
            out.push(
                section(
                    "Merges into",
                    None,
                    Some(self.merges_into(task, board, project.as_ref(), cx)),
                )
                .into_any_element(),
            );
        }
        let list = incoming(board, &task.id);
        if !list.is_empty() {
            let open = list.iter().filter(|t| t.status != Status::Done).count();
            let closed = task.status == Status::Done && !is_merged(task);
            let mut body = div().flex().flex_col().gap(px(8.));
            let mut rows = div().flex().flex_col().gap(px(2.));
            for t in &list {
                rows = rows.child(linked_row(self.router.clone(), board, t, None, None));
            }
            body = body.child(rows);
            if !closed && open > 0 {
                body = body.child(small_faint(if task.status == Status::Done {
                    "They go where this went."
                } else {
                    "They merge into this task's branch, and go where it goes once it's merged."
                }));
            }
            if closed {
                body = body.children(self.held_choice(
                    &task.host_id,
                    &task.id,
                    board,
                    project.as_ref(),
                    false,
                    cx,
                ));
            }
            out.push(
                section("Merging into this", None, Some(body.into_any_element()))
                    .into_any_element(),
            );
        }
        out.extend(self.stacked_on_section(task, board, project.as_ref(), cx));
        out.extend(self.levels_section(task, board, project.as_ref(), cx));
        out
    }

    /// The Select of what it merges into, or where it went once it can't change.
    fn merges_into(
        &self,
        task: &HostItem<Task>,
        board: &Board,
        project: Option<&Project>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = task.merges_into.as_ref().and_then(|id| board.tasks.get(id));
        let fixed = task.status == Status::Done || task.merging;
        let base = project
            .and_then(|p| p.base_branch.clone().filter(|b| !b.is_empty()))
            .unwrap_or_else(|| "base branch".into());
        let (st, gone_id) = target_state(board, task);
        let mut body = div().flex().flex_col().gap(px(8.));
        if fixed {
            let what: AnyElement =
                match (target, &task.merges_into) {
                    (Some(t), _) => {
                        let (router, id) = (self.router.clone(), t.id.clone());
                        let group = SharedString::from("merged-into");
                        div()
                            .id("merged-into")
                            .group(group.clone())
                            .flex()
                            .items_baseline()
                            .gap(px(4.))
                            .cursor_pointer()
                            .on_click(move |_, _, _| {
                                if let Some(r) = &router {
                                    r.open_task(&id, None, false);
                                }
                            })
                            .child(div().flex_none().child(huntaway_a11y::text(
                                if is_merged(task) {
                                    "Merged into "
                                } else {
                                    "Merges into "
                                },
                            )))
                            .child(
                                div()
                                    .flex_none()
                                    .mono()
                                    .text_px(11.5)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(format!("{} ", key_of(board, t)))),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_color(theme::fg())
                                    .group_hover(group, |s| s.underline())
                                    .child(huntaway_a11y::text(t.title.clone())),
                            )
                            .a11y(Node::new(Role::Button))
                            .into_any_element()
                    }
                    (None, Some(_)) => {
                        huntaway_a11y::text("Merges into a task that's since been deleted.")
                            .into_any_element()
                    }
                    (None, None) => {
                        huntaway_a11y::text(format!("Merges into the {base}.")).into_any_element()
                    }
                };
            body = body.child(
                div()
                    .text_px(12.5)
                    .line_height(px(18.75))
                    .text_color(theme::muted())
                    .child(what)
                    .when(task.merging && task.status != Status::Done, |d| {
                        d.child(
                            div()
                                .mt(px(4.))
                                .text_px(12.)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(
                                    "It's merging: move it out of Ready for merge to change this.",
                                )),
                        )
                    }),
            );
        } else {
            let targets = merge_targets(board, task);
            let mut options = vec![SelectOption::new("", format!("None ({base})"))];
            if let Some(into) = &task.merges_into
                && !targets.iter().any(|t| &t.id == into)
            {
                options.push(SelectOption::new(
                    into.clone(),
                    target.map_or("A deleted task".to_string(), |t| {
                        format!("{} {} ({})", key_of(board, t), t.title, status_word(t))
                    }),
                ));
            }
            for t in &targets {
                options.push(SelectOption::new(
                    t.id.clone(),
                    format!("{} {}", key_of(board, t), t.title),
                ));
            }
            let this = cx.entity().downgrade();
            let t = task.clone();
            body = body.child(
                select_frame(Select::new(
                    SharedString::from(format!("merges-into-{}", task.id)),
                    task.merges_into.clone().unwrap_or_default(),
                    options,
                ))
                .aria_label("Merges into")
                .title("The task whose branch this task's work merges into: its worktree starts from that branch, its pull request targets it, and Ready for merge merges it there")
                .on_change(move |v, _, cx| {
                    let to: Value = if v.is_empty() {
                        Value::Null
                    } else {
                        json!(v.to_string())
                    };
                    let id = t.id.clone();
                    this.update(cx, |view, cx| {
                        kept(&id, |k| k.err = None);
                        view.update_task(&t, json!({ "merges_into": to }), cx, move |_, r, _| {
                            if let Err(Some(why)) = r {
                                kept(&id, |k| {
                                    k.err =
                                        Some(format!("Couldn't change what it merges into: {why}"))
                                });
                            }
                        });
                    })
                    .ok();
                }),
            );
        }
        if !fixed
            && st == Target::Merged
            && let Some(t) = target
        {
            body = body.child(small_faint(format!(
                "{} is merged, so this goes where that went.",
                key_of(board, t)
            )));
        }
        if matches!(st, Target::Closed | Target::Deleted)
            && task.status != Status::Done
            && let Some(g) = &gone_id
        {
            body = body.children(self.held_choice(&task.host_id, g, board, project, false, cx));
        }
        body = body.children(kept(&task.id, |k| k.err.clone()).map(error));
        body.into_any_element()
    }

    /// `WithHeldChoice`: the choice over the thread while the task's merge is held.
    pub(crate) fn held_choice_over(
        &self,
        task: &HostItem<Task>,
        board: &Board,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if task.status == Status::Done {
            return None;
        }
        let (st, gone_id) = target_state(board, task);
        // A stack level whose level below was closed or deleted (API 142) is held the same way.
        let by_target = matches!(st, Target::Closed | Target::Deleted);
        let gone = if by_target {
            gone_id?
        } else {
            super::levels::held_by(task, board)?
        };
        let project = model::project_of(board, &task.host_id, task).map(|p| (*p.item).clone());
        let choice = self.held_choice(
            &task.host_id,
            &gone,
            board,
            project.as_ref(),
            !by_target,
            cx,
        )?;
        Some(
            div()
                .flex_none()
                .w_full()
                .max_w(px(768.))
                .mx_auto()
                .px(px(20.))
                .pt(px(16.))
                .child(choice)
                .into_any_element(),
        )
    }

    /// `HeldChoice`: where the open tasks merging into `gone_id` (closed without being merged, or deleted) go now, for
    /// all of them at once; with `stacked`, the open stack levels on it, which the board restacks there without its
    /// commits.
    pub(super) fn held_choice(
        &self,
        host: &str,
        gone_id: &str,
        board: &Board,
        project: Option<&Project>,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let gone = board.tasks.get(gone_id);
        let siblings: Vec<HostItem<Task>> = if stacked {
            let levels = crate::stacks::open_levels(board, host, gone_id);
            levels.into_iter().cloned().collect()
        } else {
            reaching(board, gone_id)
        };
        let first = siblings.first()?.clone();
        let gone_key = gone.map(|g| key_of(board, g));
        let base = project
            .and_then(|p| p.base_branch.clone().filter(|b| !b.is_empty()))
            .unwrap_or_else(|| "the base branch".into());
        // Where it was going: the open level below it, or what it merged into while that's open, else the base branch.
        let open = |id: Option<&str>| {
            id.and_then(|id| board.tasks.get(id))
                .filter(|t| t.status != Status::Done)
        };
        let onward_to = gone
            .filter(|_| stacked)
            .and_then(|g| open(crate::stacks::stacked_below_id(g)))
            .or_else(|| gone.and_then(|g| open(g.merges_into.as_deref())))
            .map_or_else(|| base.clone(), |t| key_of(board, t));
        let one = siblings.len() == 1;
        let them = if one {
            "it".to_string()
        } else {
            format!("them ({})", key_list(board, &siblings))
        };
        let (heir, busy) = kept(&first.id, |k| (k.heir.clone(), k.busy));
        let pick = siblings.iter().find(|t| t.id == heir).cloned();
        let choose = {
            let this = cx.entity().downgrade();
            let (host, first) = (host.to_owned(), first.id.clone());
            move |to: String, cx: &mut gpui::App| {
                let (host, first) = (host.clone(), first.clone());
                this.update(cx, |view, cx| {
                    kept(&first, |k| {
                        k.busy = true;
                        k.err = None;
                    });
                    let client = view.client.clone();
                    cx.spawn(async move |this, cx| {
                        let payload = json!({ "id": first, "to": to });
                        let r = client.mutate(&host, "tasks.mergeTarget", payload).await;
                        // Kept for the page's life, so settled with the task closed too.
                        kept(&first, |k| {
                            k.busy = false;
                            k.err = r.err().and_then(|e| super::model::error_text(&e));
                        });
                        this.update(cx, |_, cx| cx.notify()).ok();
                    })
                    .detach();
                    cx.notify();
                })
                .ok();
            }
        };
        let words = format!(
            "{}, so {}. Choose where {} now.",
            gone_key.as_ref().map_or_else(
                || {
                    format!(
                        "The task they {} was deleted",
                        if stacked { "land after" } else { "merge into" }
                    )
                },
                |k| format!("{k} was closed without being merged")
            ),
            if one {
                format!("{}'s merge waits", key_of(board, &first))
            } else {
                format!("the merges of {} wait", key_list(board, &siblings))
            },
            if one { "it goes" } else { "they all go" }
        );
        let after = if stacked {
            Some(format!(
                " The board restacks {} there, without its commits.",
                if one { "its branch" } else { "their branches" }
            ))
        } else {
            gone_key.as_ref().map(|k| {
                format!(
                    " A branch that started from {k}'s may still have its commits: its next merge asks you whether to keep them."
                )
            })
        };
        let c1 = choose.clone();
        let c2 = choose.clone();
        let c3 = choose;
        let heir_for = first.id.clone();
        let mut buttons = div().flex().flex_col().items_start().gap(px(6.)).child(
            Button::new("held-onward")
                .small()
                .disabled(busy)
                .label(match &gone_key {
                    Some(k) => format!("Go where {k} was going ({onward_to})"),
                    None => format!("Merge into {base} instead"),
                })
                .on_click(move |_, _, cx| c1("onward".into(), cx)),
        );
        if !one {
            let mut options = vec![SelectOption::new("", "Pick one of them…")];
            for t in &siblings {
                options.push(SelectOption::new(
                    t.id.clone(),
                    format!("{} {}", key_of(board, t), t.title),
                ));
            }
            let picked = pick.as_ref().map(|t| t.id.clone());
            buttons = buttons.child(
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        select_frame(Select::new(
                            SharedString::from(format!("heir-{gone_id}")),
                            heir.clone(),
                            options,
                        ))
                        .aria_label("The new target")
                        .min_w_0()
                        .flex_1()
                        .on_change(move |v, window, _| {
                            let v = v.to_string();
                            kept(&heir_for, |k| k.heir = v);
                            window.refresh();
                        }),
                    )
                    .child(
                        Button::new("held-heir")
                            .small()
                            .disabled(busy || picked.is_none())
                            .title(if stacked {
                                "It takes the closed task's place: the others land after it"
                            } else {
                                "It takes the closed task's place: the others merge into it"
                            })
                            .label(if stacked {
                                "Put the others after it"
                            } else {
                                "Make it the new target"
                            })
                            .on_click(move |_, _, cx| {
                                if let Some(p) = &picked {
                                    c2(p.clone(), cx)
                                }
                            }),
                    ),
            );
        }
        buttons = buttons.child(
            Button::new("held-close")
                .small()
                .danger()
                .disabled(busy)
                .label(format!("Close {them} too"))
                .on_click(move |_, _, cx| c3("close".into(), cx)),
        );
        let err = kept(&first.id, |k| k.err.clone());
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(alpha(st_attention(), 0.3))
                .bg(alpha(st_attention(), 0.08))
                .px(px(10.))
                .py(px(8.))
                .text_px(12.)
                .line_height(px(18.))
                .text_color(alpha(tw::amber_200(), 0.9))
                .child(
                    div()
                        .child(huntaway_a11y::text(words))
                        .children(after.map(|a| {
                            div()
                                .text_color(alpha(tw::amber_200(), 0.7))
                                .child(huntaway_a11y::text(a))
                        })),
                )
                .child(buttons)
                .children(err.map(error))
                .a11y(Node::new(Role::Group).name("Where they merge now"))
                .into_any_element(),
        )
    }
}

/// `text-[12px] text-faint`.
pub(super) fn small_faint(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_px(12.)
        .line_height(px(18.))
        .text_color(theme::faint())
        .child(huntaway_a11y::text(text))
}

/// The tasks `task` can merge into (`useTargets`): code tasks in its project with a branch of their own (or a
/// worktree to make one), not itself, not done, and none that leads back to it. Newest first.
fn merge_targets(board: &Board, task: &HostItem<Task>) -> Vec<HostItem<Task>> {
    let leads_back = |t: &HostItem<Task>| {
        let mut seen = std::collections::HashSet::from([t.id.clone()]);
        let mut stack = vec![t.clone()];
        while let Some(next) = stack.pop() {
            let start = next.start_from.as_ref().and_then(|s| {
                serde_json::to_value(s)
                    .ok()
                    .and_then(|v| v.get("task_id").and_then(Value::as_str).map(str::to_owned))
            });
            for id in [next.merges_into.clone(), start, next.parent_id.clone()]
                .into_iter()
                .flatten()
            {
                if id == task.id {
                    return true;
                }
                if !seen.insert(id.clone()) {
                    continue;
                }
                if let Some(n) = board.tasks.get(&id) {
                    stack.push(n.clone());
                }
            }
        }
        false
    };
    let mut v: Vec<HostItem<Task>> = board
        .tasks
        .values()
        .filter(|t| {
            t.kind == TaskKind::Task
                && t.host_id == task.host_id
                && t.project_id == task.project_id
                && t.id != task.id
                && t.status != Status::Done
                && !crate::model::is_scratch(t)
                && !crate::model::documents_only(t)
                && (t.use_worktree || t.branch.is_some())
                && !leads_back(t)
        })
        .cloned()
        .collect();
    v.sort_by_key(|t| std::cmp::Reverse(t.number));
    v
}
