//! The assistant's suggestions (SuggestionsCard.tsx, HE-61): tasks it suggests doing something with, each with its
//! reason, a button for each action it offers (the recommended one first) and Leave it; a click does it on the board
//! (`threads.actOnSuggestion`) and the row says what was done. A move asks first what the board's own moves ask
//! (`useConfirmDone`: Done with work that isn't merged, closing a task others merge into or land after;
//! `useConfirmTodos`: leaving In progress with the agent's todo list unfinished); Delete asks once more.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::*, px};
use huntaway_a11y::A11yExt as _;
use huntaway_widgets::controls::{Button, Variant};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, white};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use huntaway_client::board::HostItem;
use huntaway_protocol::domain::Task;

use super::super::ThreadView;
use super::super::model::{field, list_of, shown, str_of};
use super::{Tone, attention, error_line, frame, id, outcome, t};

/// Each action's button.
fn action_label(choice: &str, remind_at: Option<&str>) -> String {
    match choice {
        "done" => "Move to Done".into(),
        "wont_fix" => "Close as won't fix".into(),
        "merge" => "Merge".into(),
        "remind" => remind_label(remind_at),
        "backlog" => "Move to Backlog".into(),
        "start" => "Start".into(),
        "message" => "Send the message".into(),
        "delete" => "Delete".into(),
        "keep" => "Leave it".into(),
        other => other.into(),
    }
}

/// What a reminder's time reads as on its button: a delay (`3d`) as "in 3d", a date as "on 2026-12-01".
fn remind_label(at: Option<&str>) -> String {
    let v = at.unwrap_or("1d").trim();
    let bare = v.strip_prefix("in ").unwrap_or(v);
    let delay = bare.chars().next().is_some_and(|c| c.is_ascii_digit())
        && bare
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .trim_start()
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        && !(v.len() > 4 && v[..4].chars().all(|c| c.is_ascii_digit()) && v[4..].starts_with('-'));
    if delay {
        format!(
            "Remind me {}",
            if v.starts_with("in ") {
                v.to_owned()
            } else {
                format!("in {v}")
            }
        )
    } else {
        format!("Remind me on {v}")
    }
}

/// What a settled row says was done.
fn done_label(outcome: &Value) -> String {
    let choice = str_of(outcome, "choice").unwrap_or("");
    if choice == "remind"
        && let Some(at) = str_of(outcome, "remind_at")
    {
        return format!("Reminder set for {at}");
    }
    match choice {
        "done" => "Moved to Done",
        "wont_fix" => "Closed as won't fix",
        "merge" => "Sent to merge",
        "remind" => "Reminder set",
        "backlog" => "Moved to Backlog",
        "start" => "Started",
        "message" => "Message sent",
        "delete" => "Deleted",
        "keep" => "Left as it is",
        other => other,
    }
    .into()
}

/// A move a suggestion's row asks about first (`useConfirmDone`'s and `useConfirmTodos`' dialogs), and what it does
/// once it's said to go ahead.
pub(in crate::thread) struct MoveAsk {
    card: String,
    choice: String,
    payload: Value,
    task: HostItem<Task>,
    /// The column the pick moves the task to.
    to: &'static str,
    ask: Asking,
}

#[derive(Clone)]
enum Asking {
    /// Done, with work that isn't merged (`UnmergedModal`).
    Unmerged {
        incoming: Vec<Task>,
        levels: Vec<Task>,
    },
    /// Closed without being merged with tasks merging into it or landing after it (`ClosingModal`).
    Closing {
        incoming: Vec<Task>,
        levels: Vec<Task>,
    },
    /// Leaving In progress with its todo list unfinished (`UnfinishedModal`).
    Todos { items: Vec<(bool, String)> },
}

/// The column each pick that moves its task moves it to (the server's `Suggestions` MOVES).
fn moves_to(choice: &str) -> Option<&'static str> {
    match choice {
        "done" | "wont_fix" => Some("done"),
        "merge" => Some("ready_for_merge"),
        "backlog" => Some("backlog"),
        _ => None,
    }
}

/// The open tasks whose work goes to task `id` (MergesInto.tsx' `reachingOf`): those merging into it, and those
/// merging into one of its merged ones, and so on.
fn reaching(id: &str, tasks: &[&Task]) -> Vec<Task> {
    let mut out = vec![];
    let mut seen = std::collections::HashSet::from([id.to_owned()]);
    fn walk(
        to: &str,
        depth: usize,
        tasks: &[&Task],
        seen: &mut std::collections::HashSet<String>,
        out: &mut Vec<Task>,
    ) {
        if depth > 16 {
            return;
        }
        for t in tasks
            .iter()
            .filter(|t| t.merges_into.as_deref() == Some(to))
        {
            if !seen.insert(t.id.clone()) {
                continue;
            }
            if t.status != huntaway_protocol::domain::Status::Done {
                out.push((*t).clone());
            } else if crate::task::model::is_merged(t) {
                walk(&t.id, depth + 1, tasks, seen, out);
            }
        }
    }
    walk(id, 0, tasks, &mut seen, &mut out);
    out
}

/// "HA-3", "HA-3 and HA-4", "HA-3, HA-4 and HA-5" (`keyList`).
fn key_list(tasks: &[Task], board: &huntaway_client::board::Board, host: &str) -> String {
    let keys: Vec<String> = tasks
        .iter()
        .map(|t| {
            let project = crate::task::model::project_of(board, host, t).map(|p| &p.item);
            crate::task::model::task_key(t, project.map(|p| &**p))
        })
        .collect();
    match keys.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

impl ThreadView {
    /// A row's pick: asked about first where the board's own move would ask, then sent.
    fn suggest_pick(
        &mut self,
        card: String,
        choice: String,
        payload: Value,
        task_id: &str,
        cx: &mut Context<Self>,
    ) {
        let board = self.client.board().get();
        let task = board.tasks.get(task_id).cloned();
        let (Some(to), Some(task)) = (moves_to(&choice), task) else {
            self.suggest_go(&card, &choice, payload, false, cx);
            return;
        };
        let ask = |a: Asking| MoveAsk {
            card: card.clone(),
            choice: choice.clone(),
            payload: payload.clone(),
            task: task.clone(),
            to,
            ask: a,
        };
        if (choice == "done" || choice == "wont_fix")
            && task.status != huntaway_protocol::domain::Status::Done
        {
            let all: Vec<&Task> = board.tasks.values().map(|t| &*t.item).collect();
            let incoming = reaching(&task.id, &all);
            let levels: Vec<Task> = all
                .iter()
                .filter(|t| {
                    crate::stacks::stacked_below_id(t) == Some(task.id.as_str())
                        && t.status != huntaway_protocol::domain::Status::Done
                })
                .map(|t| (*t).clone())
                .collect();
            if choice == "wont_fix" {
                if !incoming.is_empty() || !levels.is_empty() {
                    self.cards.move_ask = Some(ask(Asking::Closing { incoming, levels }));
                    cx.notify();
                    return;
                }
            } else if task.kind == huntaway_protocol::domain::TaskKind::Task
                && task.project_id.is_some()
                && task.task_type.is_none()
            {
                // With Done, whether its work is merged: a check that fails doesn't stop the move.
                let client = self.client.clone();
                let (host, id_) = (task.host_id.to_string(), task.id.clone());
                let waiting = ask(Asking::Unmerged { incoming, levels });
                cx.spawn(async move |this, cx| {
                    let unmerged = client
                        .call(&host, "tasks.unmerged", json!({ "id": id_ }))
                        .await
                        .ok()
                        .and_then(|v| v.get("unmerged").and_then(Value::as_bool))
                        .unwrap_or(false);
                    let _ = this.update(cx, |v, cx| {
                        if unmerged {
                            v.cards.move_ask = Some(waiting);
                            cx.notify();
                        } else {
                            v.suggest_todos(waiting, cx);
                        }
                    });
                })
                .detach();
                return;
            }
        }
        self.suggest_todos(ask(Asking::Todos { items: vec![] }), cx);
    }

    /// The todo list's question (`useConfirmTodos`), or the pick sent.
    fn suggest_todos(&mut self, mut asked: MoveAsk, cx: &mut Context<Self>) {
        let t = &asked.task;
        let held: Vec<(bool, String)> = if t.status == huntaway_protocol::domain::Status::InProgress
            && asked.to != "in_progress"
            && asked.to != "needs_attention"
        {
            t.todos
                .iter()
                .filter(|x| x.status != huntaway_protocol::domain::TodoStatus::Completed)
                .map(|x| {
                    (
                        x.status == huntaway_protocol::domain::TodoStatus::InProgress,
                        x.text.clone(),
                    )
                })
                .collect()
        } else {
            vec![]
        };
        if held.is_empty() {
            self.suggest_go(&asked.card, &asked.choice, asked.payload, false, cx);
        } else {
            asked.ask = Asking::Todos { items: held };
            self.cards.move_ask = Some(asked);
            cx.notify();
        }
    }

    fn suggest_go(
        &mut self,
        card: &str,
        choice: &str,
        mut payload: Value,
        override_todos: bool,
        cx: &mut Context<Self>,
    ) {
        if override_todos && let Some(o) = payload.as_object_mut() {
            o.insert("todos_override".into(), json!(true));
        }
        self.act(
            card,
            choice,
            "threads.actOnSuggestion",
            payload,
            cx,
            |_, _, _| {},
        );
    }

    /// The dialog of the move being asked about, answered.
    fn move_answer(&mut self, go: bool, cx: &mut Context<Self>) {
        let Some(asked) = self.cards.move_ask.take() else {
            return;
        };
        cx.notify();
        if !go {
            return;
        }
        match asked.ask {
            Asking::Todos { .. } => {
                self.suggest_go(&asked.card, &asked.choice, asked.payload, true, cx)
            }
            _ => self.suggest_todos(asked, cx),
        }
    }

    /// The dialog of the move a row asks about (ConfirmDone.tsx's `UnmergedModal` and `ClosingModal`,
    /// ConfirmTodos.tsx' `UnfinishedModal`).
    fn move_dialog(&self) -> Option<AnyElement> {
        let asked = self.cards.move_ask.as_ref()?;
        let board = self.client.board().get();
        let task = &asked.task;
        let host = task.host_id.to_string();
        let project = crate::task::model::project_of(&board, &host, task).map(|p| p.item.clone());
        let key = crate::task::model::task_key(task, project.as_deref());
        let base = task
            .base_branch
            .clone()
            .filter(|b| !b.is_empty())
            .or_else(|| project.as_ref().and_then(|p| p.base_branch.clone()))
            .unwrap_or_else(|| "its base branch".into());
        let named = || {
            div().flex().flex_wrap().child(
                div()
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(format!("{key} {}", task.title))),
            )
        };
        let amber = |text: String| {
            div()
                .text_color(huntaway_widgets::theme::tw::amber_200())
                .child(huntaway_a11y::text(text))
        };
        let (title, confirm, body): (String, &str, Vec<AnyElement>) = match &asked.ask {
            Asking::Unmerged { incoming, levels } => {
                let mut body = vec![
                    named()
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(format!(
                            "\u{a0}has work that isn't merged into {base}{}. Moving it to Done doesn't merge it: Ready for merge has its agent do that. Its branch and worktree are kept.",
                            task.pr_url.as_deref().map(|u| format!(" (its pull request {} isn't merged)", huntaway_widgets::links::pr_label(u))).unwrap_or_default()
                        )))
                        .into_any_element(),
                ];
                if !incoming.is_empty() {
                    let one = incoming.len() == 1;
                    body.push(
                        amber(format!(
                            "{} {} into it: {} into {base} instead.",
                            key_list(incoming, &board, &host),
                            if one { "merges" } else { "merge" },
                            if one { "it merges" } else { "they merge" }
                        ))
                        .into_any_element(),
                    );
                }
                if !levels.is_empty() {
                    let one = levels.len() == 1;
                    body.push(amber(format!(
                        "{} {} after it: the board restacks {} onto {base} as if it were merged, without its commits.",
                        key_list(levels, &board, &host),
                        if one { "lands" } else { "land" },
                        if one { "it" } else { "them" }
                    )).into_any_element());
                }
                (
                    "Move to Done without merging?".to_owned(),
                    "Move to Done",
                    body,
                )
            }
            Asking::Closing { incoming, levels } => {
                let mut body = vec![
                    named()
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text("\u{a0}is closed without being merged."))
                        .into_any_element(),
                ];
                for (list, verb) in [
                    (incoming, ("merges", "merge", "into it")),
                    (levels, ("lands", "land", "after it")),
                ] {
                    if list.is_empty() {
                        continue;
                    }
                    let one = list.len() == 1;
                    body.push(amber(format!(
                        "{} {} {}: {}, and you'll be asked where {} now (where it was going, one of them in its place, or closed too).",
                        key_list(list, &board, &host),
                        if one { verb.0 } else { verb.1 },
                        verb.2,
                        if one { "its merge waits" } else { "their merges wait" },
                        if one { "it goes" } else { "they go" }
                    )).into_any_element());
                }
                let what = if asked.choice == "wont_fix" {
                    "won't fix"
                } else {
                    "done"
                };
                (
                    format!("Complete as {what}?"),
                    if asked.choice == "wont_fix" {
                        "Complete as won't fix"
                    } else {
                        "Complete as done"
                    },
                    body,
                )
            }
            Asking::Todos { items } => {
                let to = crate::task::model::STATUSES
                    .iter()
                    .find(|(s, _)| s.as_str() == asked.to)
                    .map_or(asked.to, |(_, l)| *l);
                let one = items.len() == 1;
                let body = vec![
                    named()
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(format!(
                            "\u{a0}stays In progress until its agent's todo list is complete. {} done:",
                            if one { "This item isn't".to_owned() } else { format!("These {} items aren't", items.len()) }
                        )))
                        .into_any_element(),
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(items.iter().map(|(doing, text)| {
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(div().text_color(if *doing { theme::fg() } else { theme::muted() }).child(huntaway_a11y::text(if *doing { "\u{25d0}" } else { "\u{25cb}" })))
                                .child(div().min_w_0().child(huntaway_a11y::text(text.clone())))
                        }))
                        .into_any_element(),
                    div()
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(format!(
                            "Its agent can finish {}. You can move it to {to} anyway.",
                            if one { "it, or drop it from its list if it no longer applies" } else { "them, or drop them from its list if they no longer apply" }
                        )))
                        .into_any_element(),
                ];
                (
                    "The todo list isn't complete".to_owned(),
                    "Move anyway",
                    body,
                )
            }
        };
        let this = self.entity.clone();
        let (no, yes, submit) = (this.clone(), this.clone(), this.clone());
        Some(
            huntaway_widgets::modal::Modal::new(
                "suggestion-move",
                huntaway_a11y::text(title),
                move |_, cx| {
                    let _ = this.update(cx, |v, cx| v.move_answer(false, cx));
                },
            )
            .max_width(448.)
            .on_submit(move |_, cx| {
                let _ = submit.update(cx, |v, cx| v.move_answer(true, cx));
            })
            .child(
                t(13., 19.5)
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .children(body)
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                Button::new("suggestion-move-cancel")
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(move |_, _, cx| {
                                        let _ = no.update(cx, |v, cx| v.move_answer(false, cx));
                                    }),
                            )
                            .child(
                                Button::new("suggestion-move-go")
                                    .primary()
                                    .label(confirm.to_owned())
                                    .on_click(move |_, _, cx| {
                                        let _ = yes.update(cx, |v, cx| v.move_answer(true, cx));
                                    }),
                            ),
                    ),
            )
            .into_any_element(),
        )
    }

    /// `SuggestionsCard`.
    pub(super) fn render_suggestions(
        &mut self,
        key: &str,
        item_id: &str,
        data: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = list_of(field(data, "suggestions"));
        let left = rows
            .iter()
            .filter(|r| field(r, "outcome").is_none_or(Value::is_null))
            .count();
        let n = rows.len();
        let title = shown(field(data, "title"));
        let board = self.client.board().get();
        let mut list = div().mt(px(8.)).flex().flex_col();
        for (index, row) in rows.iter().enumerate() {
            let card = format!("{key}/{index}");
            let task_id = shown(field(row, "task_id"));
            let task = board.tasks.get(&task_id).map(|t| t.item.clone());
            let settled = field(row, "outcome").filter(|o| !o.is_null());
            let busy = self.busy(&card).map(str::to_owned);
            let confirm = self.cards.opened.contains(&card);
            let actions: Vec<String> = list_of(field(row, "actions"))
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let remind_at = str_of(row, "remind_at").map(str::to_owned);
            let status = task.as_ref().map(|t| {
                crate::task::model::STATUSES
                    .iter()
                    .find(|(s, _)| *s == t.status)
                    .map_or_else(String::new, |(_, l)| (*l).to_owned())
            });
            let line = t(13., 19.5)
                .flex()
                .min_w_0()
                .items_baseline()
                .gap(px(8.))
                .child(
                    t(12., 18.)
                        .flex_none()
                        .mono()
                        .text_color(theme::faint())
                        .child(shown(field(row, "key"))),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(if settled.is_some() {
                            theme::muted()
                        } else {
                            theme::fg()
                        })
                        .child(
                            task.as_ref()
                                .map_or_else(|| shown(field(row, "title")), |t| t.title.clone()),
                        ),
                )
                .when_some(status, |d, s| {
                    d.child(
                        t(11., 16.5)
                            .flex_none()
                            .rounded(px(4.))
                            .bg(white(0.05))
                            .px(px(6.))
                            .py(px(2.))
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(s)),
                    )
                })
                .when_some(settled, |d, o| {
                    d.child(outcome(
                        if str_of(o, "choice") == Some("keep") {
                            Tone::Plain
                        } else {
                            Tone::Good
                        },
                        done_label(o),
                    ))
                });
            let buttons = settled.is_none().then(|| {
                let mut b = div().mt(px(6.)).flex().flex_wrap().items_center().gap(px(6.));
                let row_task = task_id.clone();
                let pick = |choice: String, card: String, item: String, thread: String| {
                    let row_task = row_task.clone();
                    move |v: &mut ThreadView, cx: &mut Context<ThreadView>| {
                        if choice == "delete" && !v.cards.opened.contains(&card) {
                            v.cards.opened.insert(card.clone());
                            cx.notify();
                            return;
                        }
                        let payload = json!({ "task_id": thread, "item_id": item, "index": index, "choice": choice });
                        v.suggest_pick(card.clone(), choice.clone(), payload, &row_task, cx);
                    }
                };
                let thread = self.task.as_ref().map(|t| t.id.clone()).unwrap_or_default();
                for (i, choice) in actions.iter().enumerate() {
                    let f = pick(choice.clone(), card.clone(), item_id.to_owned(), thread.clone());
                    let variant = if choice == "delete" {
                        Variant::Danger
                    } else if i == 0 {
                        Variant::Primary
                    } else {
                        Variant::Secondary
                    };
                    b = b.child(
                        Button::new(id(format!("{card}:{choice}")))
                            .small()
                            .variant(variant)
                            .disabled(busy.is_some())
                            .when(i == 0, |b| b.title("What the assistant recommends"))
                            .when(busy.as_deref() == Some(choice.as_str()), |b| b.child(huntaway_widgets::loading::spinner(12., theme::fg())))
                            .label(if choice == "delete" && confirm {
                                "Really delete?".to_owned()
                            } else {
                                action_label(choice, remind_at.as_deref())
                            })
                            .on_click(cx.listener(move |v, _, _, cx| f(v, cx))),
                    );
                }
                let keep = pick("keep".into(), card.clone(), item_id.to_owned(), thread);
                b.child(
                    Button::new(id(format!("{card}:keep")))
                        .small()
                        .ghost()
                        .disabled(busy.is_some())
                        .when(busy.as_deref() == Some("keep"), |b| b.child(huntaway_widgets::loading::spinner(12., theme::fg())))
                        .label("Leave it")
                        .on_click(cx.listener(move |v, _, _, cx| keep(v, cx))),
                )
            });
            list = list.child(
                div()
                    .flex_none()
                    .py(px(8.))
                    .when(index > 0, |d| d.border_t_1().border_color(theme::line()))
                    .when(settled.is_some(), |d| d.opacity(0.7))
                    .child(line)
                    .child(
                        t(12.5, 18.75)
                            .mt(px(2.))
                            .text_color(theme::muted())
                            .child(shown(field(row, "reason"))),
                    )
                    .when_some(
                        str_of(row, "message")
                            .filter(|_| settled.is_none())
                            .map(str::to_owned),
                        |d, m| {
                            d.child(
                                t(12., 18.)
                                    .mt(px(4.))
                                    .border_l_2()
                                    .border_color(theme::line())
                                    .pl(px(8.))
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(m)),
                            )
                        },
                    )
                    .children(buttons)
                    .children(
                        self.cards
                            .errors
                            .get(&card)
                            .map(|e| div().mt(px(4.)).child(error_line(e))),
                    )
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::ListItem)
                            .attr("data-testid", "suggestion"),
                    ),
            );
        }
        let list = list.a11y(
            huntaway_a11y::Node::new(huntaway_a11y::Role::List).attr("data-testid", "suggestions"),
        );
        let dialog = self.move_dialog();
        frame(left > 0)
            .label(title.clone())
            .child(
                t(12., 18.)
                    .mb(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_color(theme::faint())
                    .child(icon(
                        Icon::ListChecks,
                        14.,
                        if left > 0 {
                            attention()
                        } else {
                            theme::faint().into()
                        },
                    ))
                    .child(huntaway_a11y::text(format!(
                        "The assistant suggests what to do with {}",
                        if n == 1 {
                            "a task".to_owned()
                        } else {
                            format!("{n} tasks")
                        }
                    )))
                    .child(if left == 0 {
                        outcome(Tone::Good, "all done")
                    } else {
                        outcome(Tone::Plain, format!("{left} to go"))
                    }),
            )
            .child(
                t(13.5, 20.25)
                    .semibold()
                    .text_color(if left > 0 {
                        theme::fg()
                    } else {
                        theme::muted()
                    })
                    .child(huntaway_a11y::text(title)),
            )
            .child(list)
            .children(dialog)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_a_reminder() {
        assert_eq!(remind_label(None), "Remind me in 1d");
        assert_eq!(remind_label(Some("3d")), "Remind me in 3d");
        assert_eq!(remind_label(Some("in 2 weeks")), "Remind me in 2 weeks");
        assert_eq!(remind_label(Some("2026-12-01")), "Remind me on 2026-12-01");
    }
}
