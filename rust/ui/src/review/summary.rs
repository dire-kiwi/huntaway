//! The summaries of a task's changes at the bottom of its thread, over the composer (Review.tsx's `SummaryBar`, HE-55):
//! folded, one line says how they're going (and the start of the first one written); opened, they show in full
//! (`ChangeSummaryView`), with a way to write them again (`tasks.summarize`).

use std::collections::HashMap;

use futures::StreamExt;
use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement, Render, ScrollHandle, SharedString,
    Styled, Window, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::Client;
use huntaway_client::route::Router;
use huntaway_markdown::Markdown;
use huntaway_protocol::domain::{ChangeSummary, SummaryState, Task, TaskKind};
use huntaway_widgets::controls::Button;
use huntaway_widgets::loading::spinner;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::tooltip::Titled as _;
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::model;

pub struct SummaryBar {
    client: Client,
    router: Option<Router>,
    host: String,
    task_id: String,
    open: bool,
    busy: bool,
    err: Option<String>,
    markdowns: HashMap<String, Entity<Markdown>>,
    scroll: ScrollHandle,
    /// The summary thread it's drawn beside (a review thread's view, `ChangeSummaryView`'s `threadId`): only that
    /// summarizer's, in full, with no bar and no link to its thread.
    beside: Option<String>,
    _follow: gpui::Task<()>,
}

impl SummaryBar {
    pub fn new(
        client: Client,
        router: Option<Router>,
        host: String,
        task_id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = client.board().clone();
        let follow = cx.spawn(async move |this, cx| {
            let mut changes = board.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        SummaryBar {
            client,
            router,
            host,
            task_id,
            open: false,
            busy: false,
            err: None,
            markdowns: HashMap::new(),
            scroll: ScrollHandle::new(),
            beside: None,
            _follow: follow,
        }
    }

    /// Only the summary of `thread`, in full (see `beside`).
    pub fn beside(mut self, thread: String) -> Self {
        self.beside = Some(thread);
        self
    }

    /// Whether the bar shows for `task`: once there's a summary, or a review that passed to summarise (TaskView.tsx's
    /// `summaries`), on a task with the board's reviews (`reviews`: its Review tab).
    pub fn shows(task: &Task, reviews: bool) -> bool {
        reviews
            && (!task.summaries.is_empty()
                || task
                    .review
                    .as_ref()
                    .is_some_and(|r| r.state == huntaway_protocol::domain::ReviewState::Passed))
    }

    fn summarize(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.err = None;
        let (client, host) = (self.client.clone(), self.host.clone());
        let payload = json!({ "id": self.task_id });
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, "tasks.summarize", payload).await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                if let Err(e) = r {
                    v.err = crate::task::model::error_text(&e);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// One summarizer's summary (`SummaryBlock`).
    fn block(
        &mut self,
        task: &Task,
        s: &ChangeSummary,
        several: bool,
        waiting: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let stale = model::stale_summary(task, s);
        let color = match s.state {
            SummaryState::Running => super::st_review(),
            SummaryState::Done => theme::muted().into(),
            _ => theme::faint().into(),
        };
        let mut head = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_color(color)
            .child(if s.state == SummaryState::Running {
                spinner(12., color)
            } else {
                icon(Icon::FileText, 12., color).into_any_element()
            })
            .child(div().child(model::summary_heading(s, waiting)));
        if let Some(name) = s.name.as_ref().filter(|n| !n.is_empty()) {
            head = head.child(
                div()
                    .medium()
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(format!("· {name}"))),
            );
        }
        if !s.label.is_empty() {
            head = head.child(
                div()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(format!("· {}", s.label))),
            );
        }
        if let Some(h) = &s.head {
            head = head.child(
                div()
                    .ml_auto()
                    .mono()
                    .text_px(11.)
                    .text_color(theme::faint())
                    .child(h.chars().take(7).collect::<String>()),
            );
        }
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(several, |d| {
                d.rounded(px(6.))
                    .border_1()
                    .border_color(theme::line())
                    .p(px(10.))
            })
            .child(head);
        let skills = s.skills.clone().unwrap_or_default();
        if !skills.is_empty() || s.custom_prompt == Some(true) {
            let mut chips = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .text_px(11.)
                .text_color(theme::faint());
            for (i, k) in skills.into_iter().enumerate() {
                chips = chips.child(
                    div()
                        .id(("skill", i))
                        .rounded(px(4.))
                        .bg(theme::panel())
                        .px(px(6.))
                        .py(px(2.))
                        .mono()
                        .child(huntaway_a11y::text(k))
                        .titled(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Generic),
                            "A skill this summarizer was asked to use",
                        ),
                );
            }
            if s.custom_prompt == Some(true) {
                chips = chips.child(
                    div()
                        .rounded(px(4.))
                        .bg(theme::panel())
                        .px(px(6.))
                        .py(px(2.))
                        .child(huntaway_a11y::text("own prompt")),
                );
            }
            col = col.child(chips);
        }
        if stale {
            col = col.child(div().text_px(11.5).text_color(super::st_attention()).child(
                huntaway_a11y::text(
                    "The agent has changed the work since this summary was written.",
                ),
            ));
        }
        if let Some(text) = s
            .text
            .as_ref()
            .filter(|t| !t.is_empty() && s.state != SummaryState::Running)
        {
            let md = super::kept_markdown(
                &mut self.markdowns,
                &s.thread_id,
                text,
                &self.client,
                &task.id,
                cx,
            );
            col = col.child(super::md_block(&md, window, cx));
        }
        let id = s.thread_id.clone();
        let router = self.router.clone();
        if self.beside.is_some() {
            return col.into_any_element();
        }
        col = col.child(
            div().flex().child(
                Button::new(SharedString::from(format!("summary-thread-{id}")))
                    .small()
                    .ghost()
                    .icon(Icon::MessageSquareText, 12.)
                    .label("Summary thread")
                    .on_click(move |_, _, _| {
                        if let Some(r) = &router {
                            r.open_task(&id, None, false);
                        }
                    }),
            ),
        );
        col.into_any_element()
    }

    /// The summaries in full (`ChangeSummaryView`).
    fn summaries(
        &mut self,
        task: &Task,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let board = self.client.board().get();
        let all = task.summaries.clone();
        let running = all.iter().any(|s| s.state == SummaryState::Running);
        let auto = task.project_id.as_deref().and_then(|pid| {
            board
                .projects
                .iter()
                .find(|p| p.item.id == pid)
                .map(|p| p.item.auto_summary)
        });
        let list: Vec<ChangeSummary> = match &self.beside {
            Some(id) => all.iter().filter(|s| s.thread_id == *id).cloned().collect(),
            None => all.clone(),
        };
        let mut col = div().flex().flex_col().gap(px(10.)).text_px(12.5);
        if list.is_empty() {
            col = col.child(div().text_color(theme::muted()).child(huntaway_a11y::text(format!(
                "No summary yet. {}",
                if auto == Some(false) {
                    "This project doesn't summarise changes automatically (Settings → Review)."
                } else {
                    "An agent summarises the changes here once the task's review passes."
                }
            ))));
        }
        let several = all.len() > 1 && self.beside.is_none();
        for s in &list {
            let waiting = s.state == SummaryState::Running
                && super::model::waiting(board.tasks.get(&s.thread_id).map(|t| &*t.item)).is_some();
            let b = self.block(task, s, several, waiting, window, cx);
            col = col.child(b);
        }
        if !running && task.kind == TaskKind::Task {
            let this = cx.entity().downgrade();
            let b = Button::new("summarise")
                .small()
                .disabled(self.busy || task.running)
                .when(task.running, |b| b.title("Wait for the agent to finish"))
                .label(model::summarise_label(all.len()))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |v, cx| v.summarize(cx));
                });
            col = col.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(if self.busy {
                        b.child(spinner(12., theme::fg()))
                    } else {
                        b.icon(Icon::FileText, 12.)
                    }),
            );
        }
        if let Some(e) = &self.err {
            col = col.child(super::error_line(e.clone()));
        }
        col.into_any_element()
    }
}

impl Render for SummaryBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.client.board().get();
        let Some(task) = board.tasks.get(&self.task_id).map(|t| t.item.clone()) else {
            return div().into_any_element();
        };
        if self.beside.is_some() {
            return self.summaries(&task, window, cx);
        }
        let narrow = huntaway_widgets::narrow(window);
        let line = model::summary_line(&task);
        let open = self.open;
        let label_color = if line.running {
            super::st_review()
        } else if line.done {
            theme::fg().into()
        } else {
            theme::muted().into()
        };
        let this = cx.entity().downgrade();
        let mut button = div()
            .id("summary-bar")
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .px(px(12.))
            .py(px(6.))
            .tooltip(huntaway_widgets::tooltip::text(if open {
                "Fold the summary"
            } else {
                "Show the summary of the changes"
            }))
            .on_click(move |_, _, cx| {
                let _ = this.update(cx, |v, cx| {
                    v.open = !v.open;
                    cx.notify();
                });
            })
            .child(icon(
                if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                12.,
                theme::faint(),
            ))
            .child(if line.running {
                spinner(12., super::st_review())
            } else {
                icon(Icon::FileText, 12., theme::muted()).into_any_element()
            })
            .child(
                div()
                    .flex_none()
                    .text_color(label_color)
                    .child(huntaway_a11y::text(line.label.clone())),
            );
        if line.stale {
            button = button.child(
                div()
                    .flex_none()
                    .text_color(super::st_attention())
                    .child(huntaway_a11y::text("· out of date")),
            );
        }
        if !open && !line.preview.is_empty() {
            button = button.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(format!("· {}", line.preview))),
            );
        }
        let button = button.a11y(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                .title(if open {
                    "Fold the summary"
                } else {
                    "Show the summary of the changes"
                })
                .expanded(open),
        );
        let body = open.then(|| {
            let max = f32::from(window.viewport_size().height) * 0.45;
            div()
                .id("summary-body")
                .max_h(px(max))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .border_t_1()
                .border_color(theme::line())
                .px(px(12.))
                .py(px(10.))
                .child(self.summaries(&task, window, cx))
        });
        div()
            .flex_none()
            .px(px(if narrow { 8. } else { 20. }))
            .pb(px(8.))
            .child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(768.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::line())
                    .bg(alpha(theme::panel_2(), 0.6))
                    .text_px(12.)
                    .child(button)
                    .children(body),
            )
            .a11y(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                    .attr("data-summary-bar", if open { "open" } else { "folded" }),
            )
            .into_any_element()
    }
}
