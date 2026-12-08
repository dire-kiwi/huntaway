//! A review thread's own view (view/ReviewThreadView.tsx): a reviewer's, summarizer's or workflow step's
//! conversation, beside the review or summary it's working on. The header has the way back to the task it reviews,
//! "Review" (or "Summary", or the step's title) and the Agents and context pills and Stop, which go to a row of their
//! own when they don't fit beside the title (`useControlsFit`, as the task's header); the column beside the thread
//! (where the view has room) has what it's working on, the latest review or summary, the subagents and the agent's
//! cost and session.

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::board::{Board, HostItem};
use huntaway_client::route::Route;
use huntaway_protocol::domain::{Task, TaskType};
use huntaway_widgets::controls::{Button, IconButton};
use huntaway_widgets::text::{TextStyles, text_width};
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::section::{row, scroll_column, section};
use super::{Mode, SIDE_WIDTH, TaskView, model};

/// A summarizer's thread (`isSummaryThread`).
pub fn is_summary_thread(t: &Task) -> bool {
    t.kind == huntaway_protocol::domain::TaskKind::Review && t.task_type == Some(TaskType::Summary)
}

/// A workflow's agent step's thread (`isWorkflowThread`).
pub fn is_workflow_thread(t: &Task) -> bool {
    t.kind == huntaway_protocol::domain::TaskKind::Review && t.task_type == Some(TaskType::Workflow)
}

/// What an empty review thread shows (`NO_REVIEW`, `NO_SUMMARY`, `NO_STEP`), and its composer's placeholder.
pub fn empty_and_placeholder(t: &Task) -> (&'static str, &'static str) {
    if is_workflow_thread(t) {
        ("This step hasn't run yet.", "Ask about its findings…")
    } else if is_summary_thread(t) {
        ("No summary has been written yet.", "Ask about the changes…")
    } else {
        (
            "No review has run yet.",
            "Ask the reviewer about its findings…",
        )
    }
}

impl TaskView {
    /// The view of review thread `thread`, `width` wide.
    pub(super) fn review_thread(
        &mut self,
        thread: HostItem<Task>,
        board: Board,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let narrow = huntaway_widgets::narrow(window);
        let wide = width >= model::WIDE;
        let parent = thread
            .parent_id
            .as_ref()
            .and_then(|id| board.tasks.get(id))
            .filter(|p| p.host_id == thread.host_id)
            .cloned();
        let project = model::project_of(&board, &thread.host_id, &thread).cloned();
        let key = parent.as_ref().map(|p| {
            format!(
                "{}-{}",
                project.as_ref().map_or("T", |p| p.key.as_str()),
                p.number
            )
        });
        let summary = is_summary_thread(&thread);
        let step = is_workflow_thread(&thread);
        // Which of the task's reviewers this is, when it has several.
        let reviewer = parent
            .as_ref()
            .and_then(|p| p.review.as_ref())
            .and_then(|r| {
                (r.reviewers.len() > 1)
                    .then(|| {
                        crate::review::model::review_parts(r)
                            .into_iter()
                            .find(|p| p.thread_id == thread.id)
                            .map(|p| p.label)
                    })
                    .flatten()
                    .filter(|l| !l.is_empty())
            });
        let side = parent.is_some() && wide;
        let this = cx.entity();
        let thread_entity = self.thread_entity(&thread, window, cx);

        // The controls: the Agents pill (where the column beside the thread doesn't list the subagents), the context
        // pill and Stop.
        let mut controls: Vec<std::rc::Rc<dyn Fn() -> AnyElement>> = vec![];
        if !side && let Some(t) = &thread_entity {
            let k = format!("{}:{}", thread.host_id, thread.id);
            if self.agents_pill.as_ref().is_none_or(|(x, _)| *x != k) {
                let reveal = self.to_thread(cx);
                let t = t.clone();
                let pill = cx.new(|cx| crate::thread::agents::AgentsPill::new(t, reveal, cx));
                self.agents_pill = Some((k, pill));
            }
            if let Some((_, pill)) = &self.agents_pill
                && pill.read(cx).shows(cx)
            {
                let pill = pill.clone();
                controls.push(std::rc::Rc::new(move || pill.clone().into_any_element()));
            }
        }
        if thread.context.is_some() {
            let k = format!("{}:{}", thread.host_id, thread.id);
            if self.context_pill.as_ref().is_none_or(|(x, _)| *x != k) {
                let pill = cx.new(|_| crate::review::context::ContextPill::new());
                self.context_pill = Some((k, pill));
            }
            if let Some((_, pill)) = &self.context_pill {
                let ctx = thread.context.clone();
                if pill.read(cx).ctx != ctx {
                    pill.update(cx, |p, cx| {
                        p.ctx = ctx;
                        cx.notify();
                    });
                }
                let pill = pill.clone();
                controls.push(std::rc::Rc::new(move || pill.clone().into_any_element()));
            }
        }
        if thread.running {
            let (this, t) = (this.clone(), thread.clone());
            controls.push(std::rc::Rc::new(move || {
                let (this, t) = (this.clone(), t.clone());
                Button::new("stop")
                    .small()
                    .child(icon(Icon::Square, 11., theme::fg()))
                    .label("Stop")
                    .on_click(move |_, _, cx| {
                        this.update(cx, |v, cx| {
                            v.run_showing(
                                "Couldn't stop the reviewer",
                                &t,
                                "tasks.stop",
                                json!({ "id": t.id }),
                                cx,
                            )
                        })
                    })
                    .into_any_element()
            }));
        }

        // The controls beside the title while they fit (`useControlsFit(true, width, thread.id)`).
        let title = if step {
            thread.title.clone()
        } else if summary {
            "Summary".to_owned()
        } else {
            match &reviewer {
                Some(r) => format!("Review · {r}"),
                None => "Review".to_owned(),
            }
        };
        let fits = |need: &(String, f32)| need.0 != thread.id || width >= need.1;
        if fits(&self.controls_need)
            && let Some(title_box) = self.title_box.get()
        {
            let title_w = f32::from(text_width(
                window,
                &title,
                theme::SANS,
                13.5,
                FontWeight::MEDIUM,
            ));
            let overflow = match (self.row_box.get(), self.controls_box.get()) {
                (Some(row), Some(c)) => f32::from(c.right() - (row.right() - px(12.))).max(0.),
                _ => 0.,
            };
            let short = title_w.min(model::TITLE_MIN) - f32::from(title_box.size.width) + overflow;
            if short > 0.5 {
                self.controls_need = (thread.id.clone(), width + short);
            }
        }
        let in_row = fits(&self.controls_need);

        let back = {
            let (router, parent_id, project_id) = (
                self.router.clone(),
                parent.as_ref().map(|p| p.id.clone()),
                project.as_ref().map(|p| p.id.clone()),
            );
            std::rc::Rc::new(move || {
                let Some(r) = &router else { return };
                if let Some(id) = &parent_id {
                    r.open_task(id, None, false);
                } else if let Some(id) = &project_id {
                    r.go(&Route::Board {
                        project_id: id.clone(),
                    });
                } else {
                    // `history.back()`: what the view was opened over.
                    r.close_task(false);
                }
            })
        };
        let to_board = {
            let (router, project_id) =
                (self.router.clone(), project.as_ref().map(|p| p.id.clone()));
            move |_: &gpui::ClickEvent, _: &mut Window, _: &mut gpui::App| {
                if let (Some(r), Some(id)) = (&router, &project_id) {
                    r.go(&Route::Board {
                        project_id: id.clone(),
                    });
                }
            }
        };
        let h1 = div()
            .relative()
            .min_w_0()
            .flex_shrink_1()
            .truncate()
            .text_px(13.5)
            .line_height(px(20.25))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme::fg())
            .child(self.title_box.measure())
            .map(|d| match (&reviewer, step || summary) {
                (Some(r), false) => d.child(huntaway_a11y::text("Review")).child(
                    div()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(format!(" · {r}"))),
                ),
                _ => d.child(huntaway_a11y::text(SharedString::from(title.clone()))),
            })
            .a11y(Node::new(Role::Heading(1)));
        let row_el = div()
            .relative()
            .child(self.row_box.measure())
            .flex()
            .h(px(48.))
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .child({
                let back = back.clone();
                div().flex_none().when(narrow, |d| d.ml(px(-6.))).child(
                    IconButton::new("back", Icon::ChevronLeft, 16.)
                        .title("Back")
                        .on_click(move |_, _, _| back()),
                )
            })
            .when(!narrow, |d| {
                d.child(
                    div()
                        .id("review-project")
                        .flex_none()
                        .text_px(12.5)
                        .line_height(px(18.75))
                        .text_color(theme::muted())
                        .hover(|s| s.text_color(theme::fg()))
                        .on_click(to_board)
                        .child(huntaway_a11y::text(SharedString::from(
                            project.as_ref().map(|p| p.name.clone()).unwrap_or_default(),
                        )))
                        .a11y(Node::new(Role::Button)),
                )
                .child(icon(Icon::ChevronRight, 12., theme::faint()))
            })
            .when_some(key.clone(), |d, key| {
                let back = back.clone();
                d.child(
                    div()
                        .id("review-parent")
                        .flex_none()
                        .mono()
                        .text_px(12.)
                        .line_height(px(18.))
                        .text_color(theme::faint())
                        .hover(|s| s.text_color(theme::fg()))
                        .on_click(move |_, _, _| back())
                        .child(huntaway_a11y::text(SharedString::from(key)))
                        .a11y(Node::new(Role::Button)),
                )
                .child(icon(Icon::ChevronRight, 12., theme::faint()))
            })
            .child(h1)
            .child(
                div()
                    .relative()
                    .child(self.controls_box.measure())
                    .child(window_controls::no_drag())
                    .ml_auto()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .when(in_row, |d| d.children(controls.iter().map(|c| c())))
                    .when(self.mode != Mode::Page && !narrow, |d| {
                        d.child(self.panel_buttons(cx))
                    }),
            )
            .when(self.mode == Mode::Page, |d| {
                d.child(window_controls::space(window_controls::Side::Right, 12.))
            })
            .a11y(Node::new(Role::Generic).key("title-row"));
        let second = (!in_row).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .pb(px(8.))
                .child(window_controls::no_drag())
                .children(controls.iter().map(|c| c()))
        });
        let header = div()
            .flex_none()
            .border_b_1()
            .border_color(theme::line())
            .child(row_el)
            .children(second)
            .when(self.mode == Mode::Page, |d| d.child(window_controls::bar()))
            .a11y(Node::new(Role::Banner));
        let err = self.mark_err.clone().map(|e| {
            let this = this.clone();
            div()
                .flex()
                .flex_none()
                .items_start()
                .gap(px(4.))
                .border_b_1()
                .border_color(theme::line())
                .px(px(12.))
                .py(px(8.))
                .text_px(11.5)
                .line_height(px(17.25))
                .text_color(theme::tw::red_400())
                .child(div().min_w_0().flex_1().child(huntaway_a11y::text(e)))
                .child(
                    IconButton::new("dismiss", Icon::X, 12.)
                        .title("Dismiss")
                        .on_click(move |_, _, cx| {
                            this.update(cx, |v, cx| {
                                v.mark_err = None;
                                cx.notify();
                            })
                        }),
                )
        });

        let main = div()
            .min_w_0()
            .flex_1()
            .h_full()
            .children(self.thread.as_ref().map(|(_, v)| v.clone()))
            .a11y(Node::new(Role::Main));
        let aside = parent.as_ref().filter(|_| side).map(|p| {
            self.review_aside(&thread, p, key.as_deref(), step, summary, back, window, cx)
        });
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .child(self.root.measure())
            .child(header)
            .children(err)
            .child(div().flex().min_h_0().flex_1().child(main).children(aside))
            .into_any_element()
    }

    /// The column beside the thread: what it's working on, the latest review or summary, the subagents, the agent.
    #[allow(clippy::too_many_arguments)]
    fn review_aside(
        &mut self,
        thread: &HostItem<Task>,
        parent: &HostItem<Task>,
        key: Option<&str>,
        step: bool,
        summary: bool,
        back: std::rc::Rc<dyn Fn()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let working = {
            let back = back.clone();
            div()
                .child(
                    div()
                        .id("reviewing")
                        .text_px(13.)
                        .line_height(px(19.5))
                        .text_color(theme::fg())
                        .hover(|s| s.underline())
                        .on_click(move |_, _, _| back())
                        .child(
                            div()
                                .mr(px(6.))
                                .mono()
                                .text_px(12.)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(SharedString::from(
                                    key.unwrap_or_default().to_owned(),
                                ))),
                        )
                        .child(huntaway_a11y::text(SharedString::from(
                            parent.title.clone(),
                        )))
                        .flex()
                        .a11y(Node::new(Role::Button)),
                )
                .when_some(parent.branch.clone(), |d, branch| {
                    d.child(
                        div()
                            .mt(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .mono()
                            .text_px(11.5)
                            .text_color(theme::muted())
                            .child(icon(Icon::GitBranch, 11., theme::muted()))
                            .child(div().truncate().child(huntaway_a11y::text(branch))),
                    )
                })
                .into_any_element()
        };
        let mut col = div().flex().flex_col().child(section(
            if step {
                "Working on"
            } else if summary {
                "Summarising"
            } else {
                "Reviewing"
            },
            None,
            Some(working),
        ));
        if !step {
            let k = format!("{}:{}:{}", thread.host_id, parent.id, thread.id);
            if self.review_aside.as_ref().is_none_or(|(x, _)| *x != k) {
                let (client, router, host, pid, tid) = (
                    self.client.clone(),
                    self.router.clone(),
                    parent.host_id.to_string(),
                    parent.id.clone(),
                    thread.id.clone(),
                );
                let view: gpui::AnyView = if summary {
                    cx.new(|cx| {
                        crate::review::summary::SummaryBar::new(client, router, host, pid, cx)
                            .beside(tid)
                    })
                    .into()
                } else {
                    cx.new(|cx| {
                        crate::review::ReviewView::new(client, router, host, pid, cx).beside(tid)
                    })
                    .into()
                };
                self.review_aside = Some((k, view));
            }
            let latest = self
                .review_aside
                .as_ref()
                .map(|(_, v)| v.clone().into_any_element());
            col = col.child(section(
                if summary {
                    "Latest summary"
                } else {
                    "Latest review"
                },
                None,
                latest,
            ));
        }
        if let Some(t) = self.thread_entity(thread, window, cx) {
            let reveal = self.to_thread(cx);
            col = col.children(crate::thread::agents::subagents_section(
                &t,
                self.store.as_ref(),
                reveal,
                window,
                cx,
            ));
        }
        col = col.child(section(
            if step {
                "Agent"
            } else if summary {
                "Summarizer"
            } else {
                "Reviewer"
            },
            None,
            Some(
                div()
                    .child(row(
                        "Cost",
                        model::cost(thread.cost_usd).unwrap_or_else(|| "—".into()),
                    ))
                    .child(row(
                        "Session",
                        match &thread.session_id {
                            Some(s) => div()
                                .mono()
                                .text_px(11.)
                                .child(huntaway_a11y::text(s.clone())),
                            None => div().child(huntaway_a11y::text("—")),
                        },
                    ))
                    .into_any_element(),
            ),
        ));
        scroll_column("review-side", window, cx, col.into_any_element())
            .w(px(SIDE_WIDTH))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(theme::line())
            .bg(alpha(theme::panel(), 0.4))
            .a11y(Node::new(Role::Complementary))
            .into_any_element()
    }
}
