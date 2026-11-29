//! The assistant's suggestions (SuggestionsCard.tsx, HE-61): tasks it suggests doing something with, each with its
//! reason, a button for each action it offers (the recommended one first) and Leave it; a click does it on the board
//! (`threads.actOnSuggestion`) and the row says what was done. Not ported: the questions a move asks first on the board
//! (`useConfirmDone`, `useConfirmTodos`); Delete still asks once more.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::*, px};
use huntaway_widgets::controls::{Button, Variant};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, white};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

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

impl ThreadView {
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
                let pick = |choice: String, card: String, item: String, thread: String| {
                    move |v: &mut ThreadView, cx: &mut Context<ThreadView>| {
                        if choice == "delete" && !v.cards.opened.contains(&card) {
                            v.cards.opened.insert(card.clone());
                            cx.notify();
                            return;
                        }
                        let payload = json!({ "task_id": thread, "item_id": item, "index": index, "choice": choice });
                        v.act(&card, &choice, "threads.actOnSuggestion", payload, cx, |_, _, _| {});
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
                    ),
            );
        }
        frame(left > 0)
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
