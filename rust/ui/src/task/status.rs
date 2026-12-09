//! The task's status in its details (details/StatusSection.tsx): the columns to move it to, how it ended, and what
//! it's waiting for (`StatusNotes`, beside the thread too): its place in the merge queue, the tasks it depends on, why
//! it needs attention, a usage limit, its reminder. A move out of In progress asks about an unfinished todo list, and
//! one to Done about work that isn't merged (board::move_ask).

use std::time::Duration;

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*,
    px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::board::{Board, HostItem};
use huntaway_client::wire::CallError;
use huntaway_protocol::domain::{Resolution, Status, Task, TaskKind};
use huntaway_widgets::status::status_icon;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use serde_json::json;

use super::TaskView;
use super::model;
use super::section::{error, section};
use crate::board::move_ask::{self, Asking};
use crate::composer::model::limit_queued;

/// The open tasks of its set across repositories that `t`'s merge waits for (`setMergeWaits`, HE-119): while it's
/// queued in Ready for merge, those not there, or there waiting for the user's approval.
fn set_merge_waits<'a>(t: &Task, host: &str, board: &'a Board) -> Vec<&'a HostItem<Task>> {
    if !model::merge_queued(t) {
        return vec![];
    }
    let lead = |x: &Task| x.lead_id.clone().flatten().unwrap_or_else(|| x.id.clone());
    let set = lead(t);
    board
        .tasks
        .values()
        .filter(|x| {
            &*x.host_id == host
                && x.id != t.id
                && x.kind == TaskKind::Task
                && lead(x) == set
                && x.status != Status::Done
                && (x.status != Status::ReadyForMerge
                    || x.merge_approval
                        == Some(huntaway_protocol::domain::TaskMergeApproval::Pending))
        })
        .collect()
}

/// What a set's task waits for in Ready for merge (SetWait.tsx' `useSetWait`).
pub(crate) fn set_wait(t: &Task, host: &str, board: &Board) -> Option<String> {
    let waits = set_merge_waits(t, host, board);
    if waits.is_empty() {
        return None;
    }
    let list: Vec<String> = waits
        .iter()
        .map(|t| {
            // One in Ready for merge it waits for waits for approval.
            let column = match t.status {
                Status::ReadyForMerge => "waiting for approval",
                s => model::status_label(s),
            };
            format!("{} ({column})", t.key)
        })
        .collect();
    Some(format!(
        "Waits for the rest of its set: {}. Once every open task of the set is in Ready for merge, each merges in its own project's queue.",
        list.join(", ")
    ))
}

/// What it says of its config's usage limit at `now`, and whether it waits for the reset (`UsageLimitNoteAt`): queued
/// until then, or out of usage.
fn usage_note(t: &Task, config: Option<&str>, now: i64) -> Option<(&'static str, String)> {
    let at = t.limit_reset_at.as_deref()?;
    let name = config.unwrap_or("Its config");
    let when = format!(
        "{} ({})",
        crate::analytics::usage::resets_phrase(at, now),
        crate::automations::text::reset_time(at)
    );
    if limit_queued(t) {
        return Some((
            "waiting",
            format!(
                "Waiting for {name}'s usage limit to reset: it {when}. Its agent carries on then, with any message you queue."
            ),
        ));
    }
    let out = !t.waiting && !t.running && crate::data::parse_time(at).is_some_and(|ms| ms > now);
    out.then(|| {
        (
            "out",
            format!(
                "{name} is out of usage; it {when}.{}",
                // Waiting in In progress would give up its merge slot, so another merge could start alongside it.
                if t.merging {
                    " Its merge keeps its place in the merge queue: message its agent once it has reset to carry on."
                } else {
                    ""
                }
            ),
        )
    })
}

/// What draws its view again every 30 seconds while it's kept.
struct Ticking {
    _ticks: gpui::Task<()>,
}

impl Ticking {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            _ticks: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_secs(30))
                        .await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }),
        }
    }
}

/// A note's box: `mt-2 rounded-md bg-white/[0.03] px-2.5 py-2 text-[12px] text-muted`.
fn note_box() -> gpui::Div {
    div()
        .mt(px(8.))
        .rounded(px(6.))
        .bg(white(0.03))
        .px(px(10.))
        .py(px(8.))
        .text_px(12.)
        .line_height(px(18.))
        .text_color(theme::muted())
}

impl TaskView {
    /// The task's status, to move it on (`StatusSection`), with what it waits for.
    pub(super) fn status_section(
        &mut self,
        task: &HostItem<Task>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity();
        // `grid gap-0.5` of `py-1.5` rows of 12.5px text on 1.5: 30.75px each, 32.75 apart, from half a pixel down (the
        // section's padding and title above them), each snapped as Chromium snaps it.
        let rows =
            huntaway_widgets::text::chromium_rows(model::STATUSES.len(), 0.5, 32.75, 6., 12.5, 1.5);
        let mut list = div().flex().flex_col();
        let last = model::STATUSES.len() - 1;
        for (i, ((s, label), (h, pad))) in model::STATUSES.into_iter().zip(rows).enumerate() {
            // The gap is between rows: the last has none under it.
            let h = if i == last { h - 2. } else { h };
            let active = task.status == s;
            let this = this.clone();
            let t = task.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("status-{}", s.as_str())))
                    .h(px(h))
                    .flex_none()
                    .child(
                        div()
                            .h(px(h - 2.))
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .rounded(px(6.))
                            .px(px(8.))
                            .pt(px(pad))
                            .text_px(12.5)
                            .line_height(px(18.75))
                            .when(active, |d| d.bg(theme::raised()).text_color(theme::fg()))
                            .when(!active, |d| {
                                d.text_color(theme::muted())
                                    .hover(|h| h.bg(white(0.03)).text_color(theme::fg()))
                            })
                            .child(
                                div()
                                    .h(px(18.75))
                                    .flex()
                                    .items_center()
                                    .child(status_icon(model::widget_status(s), 13)),
                            )
                            .child(huntaway_a11y::text(label))
                            .when(active && task.running, |d| {
                                d.child(
                                    div()
                                        .ml_auto()
                                        .child(huntaway_widgets::status::running_dot()),
                                )
                            }),
                    )
                    .on_click(move |_, window, cx| {
                        this.update(cx, |v, cx| v.set_status(&t, s, window, cx))
                    })
                    .a11y({
                        let node = huntaway_a11y::Node::new(huntaway_a11y::Role::Button);
                        if active {
                            node.attr("class", "bg-raised text-fg")
                        } else {
                            node
                        }
                    }),
            );
        }
        let resolution = (task.status == Status::Done).then(|| {
            let current = task.resolution.unwrap_or(Resolution::Done);
            let mut seg = div()
                .ml_auto()
                .flex()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line())
                .p(px(2.));
            for r in Resolution::ALL {
                let this = this.clone();
                let t = task.clone();
                let label = match r {
                    Resolution::Done => "Done",
                    Resolution::NotDone => "Not done",
                    Resolution::WontFix => "Won't fix",
                };
                seg = seg.child(
                    div()
                        .id(SharedString::from(format!("resolution-{}", r.as_str())))
                        .flex()
                        .items_center()
                        .h(px(24.))
                        .rounded(px(4.))
                        .px(px(8.))
                        .text_tw_xs()
                        .when(r == current, |d| {
                            d.bg(theme::raised()).text_color(theme::fg())
                        })
                        .when(r != current, |d| {
                            d.text_color(theme::muted())
                                .hover(|h| h.text_color(theme::fg()))
                        })
                        .child(huntaway_a11y::text(label))
                        .on_click(move |_, _, cx| {
                            this.update(cx, |v, cx| {
                                v.change(
                                    &t,
                                    "status",
                                    json!({ "resolution": r.as_str() }),
                                    true,
                                    cx,
                                )
                            })
                        })
                        .a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                .pressed(r == current),
                        ),
                );
            }
            div()
                .mt(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_px(12.)
                .child(
                    div()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("Resolution")),
                )
                .child(seg)
        });
        let body = div()
            .child(list)
            .children(resolution)
            .children(self.status_notes(task, window, cx))
            .children(self.part_error("status"));
        section("Status", None, Some(body.into_any_element())).into_any_element()
    }

    /// What the task is waiting for, beside its status (`StatusNotes`).
    pub(super) fn status_notes(
        &mut self,
        task: &HostItem<Task>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let boxed = |text: String| {
            note_box()
                .child(huntaway_a11y::text(text))
                .into_any_element()
        };
        let mut out = vec![];
        let board = self.client.board().get();
        if model::merge_queued(task) {
            // G2.3: a stack level waits for the one below it (`useStackWait`), a set's task for the rest of its set.
            out.push(boxed(
                crate::stacks::stack_wait(task, &board)
                    .or_else(|| set_wait(task, &task.host_id, &board))
                    .unwrap_or_else(|| {
                        "Queued to merge. Another task in this project is merging; this one starts when it's done.".into()
                    }),
            ));
        }
        if model::merge_awaits_approval(task) {
            out.push(boxed(if task.running {
                "The merge waits for your approval. Its agent is summarizing what will be merged; then you're asked to approve or deny it in its thread.".into()
            } else {
                "The merge waits for your approval: approve or deny it in its thread. Its agent can't merge until you approve.".into()
            }));
        }
        if model::rejoins_merge(task) {
            out.push(boxed("Stepped out of the merge queue to make changes, so the tasks behind it could merge. It rejoins the end of the queue when its agent is done, unless you move it to another column first.".into()));
        }
        if model::dependency_queued(task) {
            out.push(boxed(
                "Queued. Its agent starts once the tasks it depends on are merged.".into(),
            ));
        }
        if let Some(reason) = &task.attention_reason {
            out.push(
                note_box()
                    .bg(alpha(
                        theme::status(huntaway_widgets::Status::NeedsAttention),
                        0.08,
                    ))
                    .text_color(alpha(tw::amber_200(), 0.9))
                    .child(huntaway_a11y::text(reason.clone()))
                    .into_any_element(),
            );
        }
        // G3.5: more rounds of fixes, once the review's are used up (`MoreFixRounds`).
        if task.status == Status::NeedsAttention {
            out.extend(crate::review::more_fix_rounds(
                &self.client,
                task,
                window,
                cx,
            ));
        }
        if task.limit_reset_at.is_some() {
            // "resets in 2h 10m" goes down as it's read.
            window.use_keyed_state("usage-limit-note", cx, |_, cx| Ticking::new(cx));
            let config = model::task_config(&board, &task.host_id, task).map(|c| c.name.clone());
            let now = huntaway_widgets::time::now_ms();
            if let Some((state, text)) = usage_note(task, config.as_deref(), now) {
                out.push(
                    note_box()
                        .child(huntaway_a11y::text(text))
                        .a11y(Node::new(Role::Generic).attr("data-usage-limit", state))
                        .into_any_element(),
                );
            }
        }
        if let Some(at) = &task.remind_at {
            let t = task.clone();
            out.push(
                note_box()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(huntaway_a11y::text(format!(
                                "Reminder {}",
                                crate::automations::text::medium_time(at)
                            )))
                            .children(task.reminder.clone().filter(|r| !r.is_empty()).map(|r| {
                                div().text_color(theme::fg()).child(huntaway_a11y::text(r))
                            })),
                    )
                    .child(
                        div()
                            .id("clear-reminder")
                            .flex_none()
                            .text_color(theme::faint())
                            .hover(|s| s.text_color(theme::fg()))
                            .cursor_pointer()
                            .child("Clear")
                            .on_click(cx.listener(move |v, _, _, cx| v.clear_reminder(&t, cx)))
                            .a11y(Node::new(Role::Button).text("Clear")),
                    )
                    .into_any_element(),
            );
        }
        out.extend(
            self.details
                .errs
                .get("marks")
                .cloned()
                .map(|e| error(e).mt(px(8.)).into_any_element()),
        );
        out
    }

    fn clear_reminder(&mut self, task: &HostItem<Task>, cx: &mut Context<Self>) {
        self.details.errs.remove("marks");
        let saving = self
            .client
            .save_marks(&task.host_id, &task.id, json!({ "remind_at": null }));
        cx.spawn(async move |this, cx| {
            if let Err(e) = saving.await
                && let Some(why) = model::error_text(&e)
            {
                let _ = this.update(cx, |v, cx| {
                    v.details.errs.insert("marks", why);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Moves the task, once its todo list (`useConfirmTodos`) and, to Done, its unmerged work (`useConfirmDone`) let
    /// it go.
    fn set_status(
        &mut self,
        task: &HostItem<Task>,
        status: Status,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.details.errs.remove("status");
        let items = move_ask::held_todos(task, status);
        if items.is_empty() {
            self.check_done(task, status, false, cx);
            return;
        }
        self.details.asking = Some((
            task.clone(),
            status,
            false,
            Asking::Todos { to: status, items },
        ));
        cx.notify();
    }

    /// To Done, asks first if its work isn't merged; `todos`: its unfinished list was let go.
    fn check_done(
        &mut self,
        task: &HostItem<Task>,
        status: Status,
        todos: bool,
        cx: &mut Context<Self>,
    ) {
        if status != Status::Done || !move_ask::checks_unmerged(task) {
            self.move_task(task, status, todos, cx);
            return;
        }
        let client = self.client.clone();
        let t = task.clone();
        cx.spawn(async move |this, cx| {
            // A check that fails doesn't stop the move.
            let unmerged = client
                .call(&t.host_id, "tasks.unmerged", json!({ "id": t.id }))
                .await
                .ok()
                .and_then(|v| v.get("unmerged").and_then(serde_json::Value::as_bool))
                .unwrap_or(false);
            // The task may be closed by now: it's moved all the same, and only a question needs it open.
            if !unmerged {
                let r = moved(client, &t, Status::Done, todos).await;
                Self::show_moved(&this, r, cx);
                return;
            }
            let _ = this.update(cx, |v, cx| {
                let (incoming, levels) = move_ask::left_behind(&v.client.board().get(), &t);
                v.details.asking = Some((
                    t,
                    Status::Done,
                    todos,
                    Asking::Unmerged { incoming, levels },
                ));
                cx.notify();
            });
        })
        .detach();
    }

    /// The question of a move, answered.
    fn answer_move(&mut self, go: bool, cx: &mut Context<Self>) {
        let Some((task, status, todos, ask)) = self.details.asking.take() else {
            return;
        };
        cx.notify();
        match ask {
            _ if !go => {}
            Asking::Todos { .. } => self.check_done(&task, status, true, cx),
            _ => self.move_task(&task, status, todos, cx),
        }
    }

    /// The dialog of the move being asked about.
    pub(super) fn move_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (task, _, _, ask) = self.details.asking.as_ref()?;
        let this = cx.entity().downgrade();
        Some(move_ask::dialog(
            task,
            ask,
            &self.client.board().get(),
            move |go, cx| {
                let _ = this.update(cx, |v, cx| v.answer_move(go, cx));
            },
        ))
    }

    /// Moves it, whether or not it stays open ([`moved`]).
    fn move_task(
        &mut self,
        task: &HostItem<Task>,
        status: Status,
        todos_override: bool,
        cx: &mut Context<Self>,
    ) {
        let (client, task) = (self.client.clone(), task.clone());
        cx.spawn(async move |this, cx| {
            let r = moved(client, &task, status, todos_override).await;
            Self::show_moved(&this, r, cx);
        })
        .detach();
    }

    /// Why it couldn't be moved or started, where it still shows.
    fn show_moved(
        this: &gpui::WeakEntity<Self>,
        r: Result<(), CallError>,
        cx: &mut gpui::AsyncApp,
    ) {
        let _ = this.update(cx, |v, cx| {
            if let Some(why) = r.err().and_then(|e| model::error_text(&e)) {
                v.details.errs.insert("status", why);
            }
            cx.notify();
        });
    }
}

/// Moves `task`; into In progress starts its agent, if it has none yet.
async fn moved(
    client: Client,
    task: &HostItem<Task>,
    status: Status,
    todos_override: bool,
) -> Result<(), CallError> {
    let board = client.board().get();
    let host = board.hosts.iter().find(|h| h.id == *task.host_id);
    let agents = host.is_some_and(|h| h.connected && h.agents != Some(false));
    let starts = status == Status::InProgress
        && task.status != Status::InProgress
        && task.session_id.is_none()
        && !task.running
        && agents;
    let mut patch = json!({ "status": status.as_str() });
    if todos_override {
        patch["todos_override"] = json!(true);
    }
    let payload = json!({ "id": task.id, "patch": patch });
    client
        .mutate(&task.host_id, "tasks.update", payload)
        .await?;
    if starts {
        let payload = json!({ "id": task.id, "text": "" });
        client.mutate(&task.host_id, "tasks.send", payload).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::extras::tests::task;

    fn with(patch: Value) -> Task {
        let mut v = serde_json::to_value(&*task("a", 1, "in_progress", None).item).unwrap();
        for (k, x) in patch.as_object().unwrap() {
            v[k] = x.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn says_what_its_usage_limit_does() {
        let at = "2026-12-01T12:00:00.000Z";
        let now = crate::data::parse_time("2026-12-01T10:00:00.000Z").unwrap();
        let t = with(json!({ "limit_reset_at": at, "waiting": true }));
        let (state, text) = usage_note(&t, Some("Work"), now).unwrap();
        assert_eq!(state, "waiting");
        assert!(text.starts_with("Waiting for Work's usage limit to reset: it resets in 2h ("));
        let t = with(json!({ "limit_reset_at": at, "waiting": false, "merging": true }));
        let (state, text) = usage_note(&t, None, now).unwrap();
        assert_eq!(state, "out");
        assert!(text.starts_with("Its config is out of usage; it resets in 2h ("));
        assert!(text.contains("keeps its place in the merge queue"));
        // Nothing once it has reset, or while it works.
        assert_eq!(usage_note(&t, None, now + 3 * 3_600_000), None);
        let t = with(json!({ "limit_reset_at": at, "running": true }));
        assert_eq!(usage_note(&t, None, now), None);
    }
}
