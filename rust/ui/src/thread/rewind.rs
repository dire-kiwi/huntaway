//! Rewinding from the thread (G3.5; ItemList.tsx's `RewindMark` and Thread.tsx's `TurnsCtx`): beside a user message
//! that started a turn, a button (shown under the pointer) that asks how far to rewind to before it, or "rewound" once a
//! rewind went back past it. The turns are the task's `checkpoints.turns`, read while the thread is shown; the dialog is
//! the task's [`crate::review::rewind::RewindFlow`], which its composer draws.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use huntaway_client::query::QueryOptions;
use huntaway_protocol::rpc::checkpoints::{Turn, Turns};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, white};
use huntaway_widgets::tooltip::Titled as _;
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::ThreadView;
use crate::code::held::Held;
use crate::review::model;

/// The task's turns, and each message's first turn as last worked out.
#[derive(Default)]
pub(super) struct ThreadTurns {
    held: Option<Held<Turns>>,
    seen: Option<Rc<Turns>>,
    by_message: Rc<HashMap<i64, Turn>>,
}

impl ThreadView {
    /// Starts reading the task's turns, once it's known to keep them (a task with a worktree of its own).
    pub(super) fn follow_turns(&mut self, cx: &mut Context<Self>) {
        let Some(task) = &self.task else { return };
        if self.turns.held.is_some() || !model::has_turns(task) {
            return;
        }
        self.turns.held = Some(Held::new(
            &self.client,
            &self.host,
            "checkpoints.turns",
            json!({ "task_id": task.id }),
            QueryOptions::default(),
            cx,
        ));
    }

    fn by_message(&mut self) -> Rc<HashMap<i64, Turn>> {
        let now = self.turns.held.as_ref().and_then(Held::value);
        let same = match (&now, &self.turns.seen) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.turns.by_message = Rc::new(match now.as_deref() {
                Some(Turns::Available(t)) => model::turns_by_message(&t.turns),
                Some(Turns::NotAvailable(t)) => model::turns_by_message(&t.turns),
                None => HashMap::new(),
            });
            self.turns.seen = now;
        }
        self.turns.by_message.clone()
    }

    /// The mark beside user message `key` (its write number), if it started a turn.
    pub(super) fn rewind_mark(
        &mut self,
        key: &str,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let n: i64 = key.parse().ok()?;
        let turn = self.by_message().get(&n)?.clone();
        if turn.stale {
            return Some(
                div()
                    .id(SharedString::from(format!("rewound-{n}")))
                    .mr(px(8.))
                    .flex_none()
                    .self_center()
                    .text_px(11.)
                    .text_color(theme::faint())
                    // As wide as Chromium makes it, so the bubble's margin starts where it does.
                    .child(huntaway_widgets::text::sized_text(
                        window,
                        "rewound",
                        theme::SANS,
                        11.,
                        gpui::FontWeight::NORMAL,
                    ))
                    .titled(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Generic),
                        "A rewind went back to before this message",
                    )
                    .into_any_element(),
            );
        }
        model::rewind_reason(&turn).is_none().then(|| {
            let (client, host, task) = (
                self.client.clone(),
                self.host.clone(),
                self.task.as_ref().map(|t| t.id.clone()).unwrap_or_default(),
            );
            let _ = cx;
            div()
                .id(SharedString::from(format!("rewind-{n}")))
                .mr(px(4.))
                .flex_none()
                .self_center()
                .rounded(px(4.))
                .p(px(4.))
                .opacity(0.)
                .group_hover("user-row", |s| s.opacity(1.))
                .hover(|s| s.bg(white(0.05)))
                .on_click(move |_, _, cx| {
                    let flow = crate::review::rewind::rewind_of(&client, &host, &task, cx);
                    let turn = turn.clone();
                    flow.update(cx, |f, cx| f.open_dialog(turn, cx));
                })
                .child(icon(Icon::History, 13., theme::faint()))
                .titled(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Button),
                    "Rewind to here: put the files back to how they were before this message",
                )
                .into_any_element()
        })
    }
}
