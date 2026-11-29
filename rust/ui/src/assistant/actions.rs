//! The assistant's Actions tab (`task/ActionLog.tsx`): every call its approval rules asked about or turned away,
//! newest first, with what it was called with, how it ended and who answered (`approvalRules.log`, read again on the
//! profile's `approval_log` events through huntaway-client's query triggers).

use gpui::{
    Context, Hsla, IntoElement, ParentElement, Render, SharedString, Styled, Window, div,
    prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::HostItem;
use huntaway_client::route::Router;
use huntaway_protocol::contracts::{ActionOutcome, ApprovalAction};
use huntaway_protocol::domain::Task;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use serde_json::json;

use super::{Reads, decoded};
use crate::settings::parts::{Para, time_ago};

/// What an entry came to, in words (`outcomeText`).
pub fn outcome_text(a: &ApprovalAction) -> String {
    let by = a.answered_by.map(|b| b.as_str());
    match a.outcome {
        ActionOutcome::Pending => "Waiting for your answer".into(),
        ActionOutcome::Blocked => "Blocked by a never rule".into(),
        ActionOutcome::Skipped => "Skipped: you sent a message instead of answering".into(),
        ActionOutcome::Expired => match by {
            Some("expiry") => "Expired: nobody answered it in time".into(),
            Some("ended") => "Expired: its run ended first".into(),
            _ => "Expired".into(),
        },
        o => {
            let word = o.as_str();
            match by {
                Some(b) => {
                    let who = match b {
                        "user" => "you, on the board",
                        "push" => "you, from a notification",
                        "telegram" => "you, on Telegram",
                        "mode" => "Don't ask mode",
                        "rule" => "a never rule",
                        other => other,
                    };
                    let mut c = word.chars();
                    let first = c
                        .next()
                        .map(|f| f.to_uppercase().collect::<String>())
                        .unwrap_or_default();
                    format!("{first}{} by {who}", c.as_str())
                }
                None => word.into(),
            }
        }
    }
}

fn outcome_style(o: ActionOutcome) -> (Hsla, Hsla) {
    let attention: Hsla = theme::status(huntaway_widgets::Status::NeedsAttention).into();
    match o {
        ActionOutcome::Pending => (alpha(attention, 0.1), attention),
        ActionOutcome::Allowed => (alpha(tw::emerald_500(), 0.1), tw::emerald_300().into()),
        ActionOutcome::Denied | ActionOutcome::Blocked => {
            (alpha(tw::red_500(), 0.1), tw::red_300().into())
        }
        ActionOutcome::Expired | ActionOutcome::Skipped => (white(0.05), theme::muted().into()),
    }
}

/// The Actions tab of an assistant (`ActionLog`).
pub struct ActionLogView {
    client: Client,
    router: Option<Router>,
    reads: Reads,
    host: String,
    profile_id: String,
    task_id: String,
}

impl ActionLogView {
    pub fn new(client: Client, router: Option<Router>, task: &HostItem<Task>) -> Self {
        Self {
            reads: Reads::new(client.clone()),
            client,
            router,
            host: task.host_id.to_string(),
            profile_id: task.profile_id.clone(),
            task_id: task.id.clone(),
        }
    }
}

impl Render for ActionLogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.reads.begin();
        let host = self.host.clone();
        let read = self.reads.get(
            &host,
            "approvalRules.log",
            json!({"profile_id": self.profile_id}),
            cx,
        );
        self.reads.end();
        let (log, error) = decoded::<Vec<ApprovalAction>>(&read);
        let board = self.client.board().get();
        let mut col = div().mx_auto().max_w(px(768.)).px(px(20.)).py(px(20.)).child(
            div().mb(px(12.)).child(Para::new(
                "The calls the assistant's approval rules asked you about or turned away (see Rules in its details), newest first.",
                theme::muted(),
                12.5,
                18.75,
            )),
        );
        if let Some(e) = &error {
            col = col.child(
                div()
                    .text_px(12.5)
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text(format!("Couldn't load the log: {e}"))),
            );
        }
        if log.is_none() && error.is_none() {
            col = col.child(
                div()
                    .text_px(12.5)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("Loading…")),
            );
        }
        if log.as_ref().is_some_and(Vec::is_empty) {
            col = col.child(
                div()
                    .rounded(px(12.))
                    .border_1()
                    .border_dashed()
                    .border_color(theme::line())
                    .p(px(24.))
                    .text_center()
                    .text_px(13.)
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(
                        "Nothing yet: calls that a rule asks about or blocks are listed here.",
                    )),
            );
        }
        let mut list = div().flex().flex_col().gap(px(6.));
        for a in log.iter().flatten() {
            let (bg, fg) = outcome_style(a.outcome);
            let other = (a.task_id != self.task_id)
                .then(|| board.tasks.get(&a.task_id))
                .flatten();
            let other = other.map(|t| {
                let (router, id) = (self.router.clone(), t.id.clone());
                div()
                    .id(SharedString::from(format!("action-task-{}", a.id)))
                    .hover(|s| s.text_color(theme::muted()))
                    .on_click(move |_, _, _| {
                        if let Some(r) = &router {
                            r.navigate(&format!("/t/{id}"), false);
                        }
                    })
                    .child(huntaway_a11y::text(format!("in {}", t.title)))
            });
            list = list.child(
                div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme::line())
                    .bg(alpha(theme::panel(), 0.6))
                    .px(px(12.))
                    .py(px(8.))
                    .text_px(12.5)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .mono()
                                    .text_color(theme::fg())
                                    .child(huntaway_a11y::text(a.tool_name.clone())),
                            )
                            .child(
                                div()
                                    .ml_auto()
                                    .flex_none()
                                    .rounded(px(4.))
                                    .px(px(6.))
                                    .py(px(2.))
                                    .text_px(11.)
                                    .bg(bg)
                                    .text_color(fg)
                                    .child(huntaway_a11y::text(a.outcome.as_str())),
                            ),
                    )
                    .when(!a.summary.is_empty(), |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("action-summary-{}", a.id)))
                                .mt(px(2.))
                                .truncate()
                                .mono()
                                .text_px(11.5)
                                .text_color(theme::muted())
                                .tooltip(huntaway_widgets::tooltip::text(a.summary.clone()))
                                .child(huntaway_a11y::text(a.summary.clone())),
                        )
                    })
                    .child(
                        div()
                            .mt(px(4.))
                            .flex()
                            .flex_wrap()
                            .gap_x(px(12.))
                            .text_px(11.5)
                            .text_color(theme::faint())
                            .child(outcome_text(a))
                            .child(
                                div()
                                    .flex()
                                    .child(huntaway_a11y::text("rule "))
                                    .child(div().mono().child(huntaway_a11y::text(a.rule.clone())))
                                    .child(huntaway_a11y::text(format!(
                                        " ({})",
                                        a.decision.as_str()
                                    ))),
                            )
                            .children(other)
                            .child(div().ml_auto().child(time_ago(&a.created_at))),
                    ),
            );
        }
        div()
            .id("action-log")
            .size_full()
            .overflow_y_scroll()
            .child(col.child(list))
    }
}
