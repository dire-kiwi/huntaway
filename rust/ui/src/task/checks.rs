//! Fix broken checks for an open task's pull request (details/FailedChecks.tsx), in its details and beside its thread.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::board::HostItem;
use huntaway_protocol::domain::{PrChecksOutcome, Status, Task};
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::TaskView;
use super::model;
use super::section::error;
use crate::settings::parts::Rich;

impl TaskView {
    /// Fix broken checks for an open task's pull request (`FailedChecks`), with its failed checks as last read.
    pub(super) fn failed_checks(
        &mut self,
        task: &HostItem<Task>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if task.pr_url.is_none() || task.status == Status::Done {
            return None;
        }
        let this = cx.entity();
        let busy = self.details.fix_busy;
        let t = task.clone();
        let button = move || {
            let this = this.clone();
            let t = t.clone();
            Button::new("fix-checks")
                .small()
                .disabled(busy)
                .title("Read the pull request's checks now and send the agent the failed ones, with the ends of their logs, asking it to fix them and push")
                .when(busy, |b| b.child(huntaway_widgets::loading::spinner(12., theme::fg())))
                .label("Fix broken checks")
                .on_click(move |_, _, cx| {
                    this.update(cx, |v, cx| {
                        v.details.fix_busy = true;
                        v.details.errs.remove("checks");
                        v.mutate(&t.host_id, "tasks.fixChecks", json!({ "id": t.id }), cx, |v, r, _| {
                            v.details.fix_busy = false;
                            match r {
                                Ok(value) => {
                                    v.details.sent_head = value
                                        .get("pr_checks")
                                        .and_then(|c| c.get("head"))
                                        .and_then(|h| h.as_str())
                                        .map(str::to_owned)
                                }
                                Err(Some(why)) => {
                                    v.details.errs.insert("checks", why);
                                }
                                Err(None) => {}
                            }
                        })
                    })
                })
        };
        let now = huntaway_widgets::time::now_ms();
        let ago = |at: &str| {
            crate::data::parse_time(at)
                .map(|ms| huntaway_widgets::time::time_ago(ms, now))
                .unwrap_or_default()
        };
        let err = self.details.errs.get("checks").cloned().map(error);
        let Some(checks) = model::failed_checks(task) else {
            let last = model::pr_checks(task);
            let line = match last {
                Some(c) => Rich::new()
                    .sans(
                        &format!(
                            "Checks {} on ",
                            match c.outcome {
                                PrChecksOutcome::Failed => "failed",
                                PrChecksOutcome::Passed => "passed",
                                PrChecksOutcome::Pending => "pending",
                                PrChecksOutcome::None => "none",
                            }
                        ),
                        theme::faint(),
                    )
                    .mono(&c.head.chars().take(7).collect::<String>(), theme::faint())
                    .sans(&format!(" as last read, {}", ago(&c.since)), theme::faint()),
                None => Rich::new().sans("Reads the pull request's checks now", theme::faint()),
            };
            return Some(
                div()
                    .mt(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(button())
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .text_px(11.)
                                    .line_height(px(16.5))
                                    .text_color(theme::faint())
                                    .child(line.build()),
                            ),
                    )
                    .children(err)
                    .a11y(Node::new(Role::Generic).attr("data-checks", "none"))
                    .into_any_element(),
            );
        };
        let n = checks.failed.len() as i64 + checks.more_failed;
        let mut list = div().mt(px(6.)).flex().flex_col().gap(px(2.));
        for (i, c) in checks.failed.iter().enumerate() {
            let url = c.url.clone();
            list = list.child(
                div()
                    .flex()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(6.))
                    .child(
                        div()
                            .id(SharedString::from(format!("check-{i}")))
                            .truncate()
                            .text_color(theme::fg())
                            .when_some(url, |d, u| {
                                d.cursor_pointer().hover(|s| s.underline()).on_click(
                                    move |_, _, cx| huntaway_widgets::links::open_url(cx, &u),
                                )
                            })
                            .child(huntaway_a11y::text(c.name.clone()))
                            .a11y(match &c.url {
                                Some(u) => Node::new(Role::Link)
                                    .attr("href", u.clone())
                                    .attr("target", "_blank"),
                                None => Node::new(Role::Text),
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_px(11.)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(c.conclusion.replace('_', " "))),
                    ),
            );
        }
        if checks.more_failed > 0 {
            list = list.child(div().text_color(theme::faint()).child(huntaway_a11y::text(
                format!("and {} more", checks.more_failed),
            )));
        }
        let sent = self.details.sent_head.as_deref() == Some(checks.head.as_str());
        Some(
            div()
                .mt(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(alpha(tw::red_500(), 0.2))
                .bg(alpha(tw::red_500(), 0.06))
                .p(px(8.))
                .text_px(12.)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(tw::red_300())
                        .child(icon(Icon::CircleX, 12., tw::red_300()))
                        .child(
                            div()
                                .flex()
                                .gap(px(4.))
                                .child(huntaway_a11y::text(format!(
                                    "{n} check{} failed on",
                                    if n == 1 { "" } else { "s" }
                                )))
                                .child(div().mono().text_px(11.5).child(huntaway_a11y::text(
                                    checks.head.chars().take(7).collect::<String>(),
                                ))),
                        )
                        .child(
                            div()
                                .id("checks-since")
                                .ml_auto()
                                .flex_none()
                                .text_px(11.)
                                .text_color(theme::faint())
                                .tooltip(huntaway_widgets::tooltip::text(format!(
                                    "Read from GitHub {} or since",
                                    crate::automations::text::locale_string(&checks.since)
                                )))
                                .child(huntaway_a11y::text(ago(&checks.since))),
                        ),
                )
                .child(list)
                .child(
                    div()
                        .mt(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(button())
                        .when(sent, |d| {
                            d.child(
                                div()
                                    .text_px(11.)
                                    .text_color(theme::muted())
                                    .child(huntaway_a11y::text("Sent to the agent")),
                            )
                        })
                        .when(checks.pending > 0, |d| {
                            d.child(
                                div()
                                    .ml_auto()
                                    .text_px(11.)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(format!(
                                        "{} still running",
                                        checks.pending
                                    ))),
                            )
                        }),
                )
                .children(err.map(|e| e.mt(px(8.))))
                .into_any_element(),
        )
    }
}
