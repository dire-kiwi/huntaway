//! Subagents (apps/web/src/components/task/thread/subagents.tsx): their rows in the thread that started them, and a
//! subagent's own thread in place of the main one.

use std::rc::Rc;

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};
use huntaway_a11y::{A11yExt as _, Node as A11yNode, Role as A11yRole};
use huntaway_widgets::loading::spinner;
use huntaway_widgets::status::running_dot;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, Status, icon, tooltip};

use super::model::{self, Call, Row, Subagent, SubagentStatus, ToolResult};
use super::rows::{Said, chevron, gpui_line, id, summary_color, t, user_message};
use super::text::Drift;
use super::tools::code_block;
use super::{Entry, ThreadView, VIEWING, column, pads};

impl ThreadView {
    /// Shows subagent `id`'s own thread in place of the main one, at its latest, or the main one again, where it was
    /// left (its list keeps its place).
    pub fn show_subagent(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.viewing = id;
        self.sub_scroll = gpui::ScrollHandle::new();
        self.sub_scroll.scroll_to_bottom();
        // Escape goes back from it (`back_from_subagent`).
        VIEWING.with(|v| *v.borrow_mut() = self.viewing.is_some().then(|| self.entity.clone()));
        self.older_failed = false;
        self.load_back_to_viewed(cx);
        cx.notify();
    }

    /// The thread changed: a subagent's own, if it's shown and was at its end (within 80px, as Thread.tsx's `pinned`),
    /// goes on to its new one.
    pub(super) fn follow_subagent(&self) {
        let at = &self.sub_scroll;
        if self.viewing.is_some() && at.max_offset().y + at.offset().y < px(80.) {
            at.scroll_to_bottom();
        }
    }

    /// The subagent whose own thread is shown, if one is.
    pub fn viewing(&self) -> Option<&str> {
        self.viewing.as_deref()
    }

    /// The thread's subagents, newest first with the running ones on top (AgentsPill.tsx's `useSubagentList`).
    pub fn subagent_list(&self) -> Vec<Rc<model::Subagent>> {
        let mut list: Vec<Rc<model::Subagent>> = self
            .model
            .subagent_order
            .iter()
            .rev()
            .filter_map(|id| self.model.subagents.get(id).cloned())
            .collect();
        list.sort_by_key(|s| s.status != model::SubagentStatus::Running);
        list
    }

    /// Back from a subagent's own thread to the one that started it (or the main one): Escape's, before the task
    /// panel's. False when no subagent's thread is shown.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.viewing.clone() else {
            return false;
        };
        let parent = self.model.subagents.get(&id).and_then(|s| s.parent.clone());
        self.show_subagent(parent, cx);
        true
    }

    /// The main thread again, at subagent `id`'s row, opened (and what hid it: the finished turn it's folded
    /// in, the subagents that started it, the group's earlier calls): the subagent bar's "Show in thread".
    pub fn reveal_subagent(&mut self, id: &str, cx: &mut Context<Self>) {
        let line = model::lineage(&self.model.subagents, id);
        for sub in &line {
            self.open.insert(format!("sub:{sub}"));
        }
        let folded = self.entries.iter().find_map(|e| match e {
            Entry::Folded(_, t) if t.calls.iter().any(|c| line.contains(c)) => Some(t.at.clone()),
            _ => None,
        });
        if folded.is_some_and(|at| self.open.insert(format!("turn:{at}"))) {
            let entries = self.entries_now();
            self.set_entries(entries, cx);
            // It's scrolled to the row, below, not kept where it was.
            self.keep_at = None;
        }
        // The outermost: the row in the main conversation.
        let top = line.last().cloned().unwrap_or_else(|| id.to_owned());
        let at = self.entries.iter().position(|e| match e {
            Entry::Row(_, row) => match &**row {
                Row::Tools { calls, .. } => calls.iter().any(|c| c.id == top),
                _ => false,
            },
            _ => false,
        });
        if let Some(Entry::Row(key, _)) = at.and_then(|ix| self.entries.get(ix)) {
            self.open.insert(format!("group:{key}"));
        }
        self.show_subagent(None, cx);
        // Its rows change height: the list measures them again, then it's scrolled to the row. A list following its
        // end would go back there as it's laid out: it stops, until it's scrolled to the end again.
        self.list.pause_following_tail();
        self.list.remeasure();
        if let Some(ix) = at {
            self.list.scroll_to_reveal_item(ix);
        }
        self.reveal = Some((id.to_owned(), Rc::new(std::cell::Cell::new(None))));
        cx.notify();
    }

    /// Whether subagent `id` started before what's loaded: its call is one of the window's context items, from
    /// before its start (Thread.tsx's `paging.before`), so its own items can be too.
    pub(super) fn started_before(&self, id: &str) -> bool {
        self.thread.snap.as_ref().is_some_and(|s| {
            let context = s.context.as_ref().map_or(0, Vec::len);
            s.items
                .iter()
                .take(context)
                .any(|i| i.get("id").and_then(|v| v.as_str()) == Some(id))
        })
    }

    /// A subagent shown that started before what's loaded: the pages before, until its start is in.
    pub(super) fn load_back_to_viewed(&mut self, cx: &mut Context<Self>) {
        let Some(id) = &self.viewing else { return };
        if self.started_before(id) && self.more() && !self.thread.loading && !self.older_failed {
            self.load_older(cx);
        }
    }

    pub(super) fn render_subagent_thread(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(sub) = self.model.subagents.get(id).cloned() else {
            return div().into_any_element();
        };
        // Thread.tsx: the loader shows over a subagent's thread while it loads back to its start.
        let older = (self.more() && (self.thread.loading || self.started_before(id))).then(|| {
            self.render_older(cx)
                .a11y(A11yNode::new(A11yRole::Generic).key("older"))
                .into_any_element()
        });
        // Its column is one row starting on a whole pixel (under the 40px bar), counted afresh each frame: not what the
        // main thread's last entry left (whose cells would pile up frame by frame).
        self.drift = Drift::default();
        let (beside, over) = pads(self.narrow);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.render_subagent_bar(&sub, cx))
            .child(
                div()
                    .id("subagent-thread")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.sub_scroll)
                    .children(older)
                    .child(column(
                        self.render_subagent_own(&sub, window, cx),
                        beside,
                        over,
                        over,
                    ))
                    .a11y(
                        huntaway_a11y::handle_scroller(&self.sub_scroll)
                            .key("scroller")
                            .attr("data-autoscroll", "")
                            .attr("class", "min-h-0 flex-1 overflow-y-auto"),
                    ),
            )
            .into_any_element()
    }
    /// A subagent's call among the tool calls (subagents.tsx's `SubagentRow`): opened, what it did under it.
    pub(super) fn subagent_row(
        &mut self,
        call: &Rc<Call>,
        sub: &Rc<Subagent>,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let what = format!("sub:{}", sub.id);
        let open = self.open.contains(&what);
        let (w, show) = (what.clone(), sub.id.clone());
        // "Show in thread" scrolls to this row once it's drawn.
        let reveal = self
            .reveal
            .as_ref()
            .filter(|(id, _)| *id == sub.id)
            .map(|(_, at)| at.clone());
        let flash = self.flash.as_ref().is_some_and(|(id, _)| *id == sub.id);
        div()
            .rounded(px(4.))
            .relative()
            .when(flash, |d| d.bg(alpha(theme::accent(), 0.1)))
            .children(reveal.map(|at| {
                gpui::canvas(move |bounds, _, _| at.set(Some(bounds)), |_, _, _, _| {})
                    .absolute()
                    .inset_0()
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(height))
                    .rounded(px(4.))
                    .hover(|s| s.bg(white(0.03)))
                    .child(
                        div()
                            .id(id(what))
                            .flex()
                            .min_w_0()
                            .flex_1()
                            .h_full()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .text_size(px(12.5))
                            .line_height(px(18.75))
                            .on_click(cx.listener(move |v, _, _, cx| v.toggle(w.clone(), cx)))
                            .child(chevron(12., theme::faint(), open))
                            .child(icon(Icon::Bot, 13., theme::muted()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(theme::muted())
                                    .child(huntaway_a11y::text(sub.kind().to_owned())),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(summary_color())
                                    .child(huntaway_a11y::text(sub.title())),
                            )
                            .child(div().ml_auto().child(status_badge(sub, false)))
                            .a11y(A11yNode::new(A11yRole::Button).expanded(open)),
                    )
                    .child(
                        div()
                            .id(id(format!("open:{}", sub.id)))
                            .mr(px(4.))
                            .flex_none()
                            .rounded(px(4.))
                            .p(px(4.))
                            .hover(|s| s.bg(white(0.05)))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.show_subagent(Some(show.clone()), cx)
                            }))
                            .tooltip(tooltip::text("Open its thread"))
                            .child(icon(Icon::Maximize2, 12., theme::faint()))
                            .a11y(
                                A11yNode::new(A11yRole::Button)
                                    .name("Open subagent thread")
                                    .title("Open its thread"),
                            ),
                    ),
            )
            .when(open, |d| d.child(self.subagent_body(call, sub, window, cx)))
            .a11y(A11yNode::new(A11yRole::Generic).attr("data-tool-row", ""))
            .into_any_element()
    }

    /// A subagent's conversation inline, under its row (`SubagentBody`).
    fn subagent_body(
        &mut self,
        call: &Rc<Call>,
        sub: &Rc<Subagent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let meta: Vec<String> = sub
            .model
            .iter()
            .cloned()
            .chain(sub.tool_uses_text())
            .collect();
        let mut kids: Vec<AnyElement> = vec![];
        if !meta.is_empty() {
            self.drift.add(17.25 - gpui_line(17.25));
            kids.push(
                t(11.5, 17.25)
                    .text_color(theme::faint())
                    .child(meta.join(" \u{b7} "))
                    .into_any_element(),
            );
        }
        if !sub.prompt.is_empty() {
            kids.push(self.collapsible(
                format!("prompt:{}", sub.id),
                Icon::FileText,
                "Prompt",
                &sub.prompt,
                cx,
            ));
        }
        kids.extend(self.subagent_items(sub, call.result.as_ref(), false, window, cx));
        div()
            .mt(px(4.))
            .mb(px(8.))
            .ml(px(13.))
            .border_l_1()
            .border_color(theme::line())
            .pr(px(8.))
            .pl(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(kids)
            .into_any_element()
    }

    /// What a subagent did, and its report (`SubagentItems`). Its permission prompts are answered in the main thread,
    /// so they're left out inline and shown in its own thread (`with_prompts`).
    fn subagent_items(
        &mut self,
        sub: &Rc<Subagent>,
        result: Option<&ToolResult>,
        with_prompts: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let own: Vec<Rc<Row>> = self
            .model
            .child_items
            .get(&sub.id)
            .map(|rows| {
                rows.iter()
                    .filter(|r| with_prompts || !matches!(&***r, Row::Permission { .. }))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let running = self.running() && sub.status == SubagentStatus::Running;
        let has_text = own.iter().any(|r| matches!(&**r, Row::Text { .. }));
        let report = model::report_text(sub, result);
        let mut out: Vec<AnyElement> = own
            .iter()
            .map(|r| self.render_row(r.key(), r, running, window, cx))
            .collect();
        if sub.status == SubagentStatus::Running {
            out.push(
                t(12., 18.)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_color(theme::muted())
                    .child(running_dot())
                    .child(
                        sub.activity
                            .clone()
                            .unwrap_or_else(|| "Working\u{2026}".into()),
                    )
                    .into_any_element(),
            );
        }
        match result {
            Some(r) if sub.status == SubagentStatus::Failed && r.is_error => {
                out.push(code_block(
                    format!("{}-failed", sub.id),
                    &r.content,
                    320.,
                    true,
                    Some(&self.drift),
                ));
            }
            _ => {
                if !has_text && let Some(report) = &report {
                    out.push(
                        self.markdown(&format!("report:{}", sub.id), report, cx)
                            .into_any_element(),
                    );
                }
            }
        }
        if sub.status == SubagentStatus::Stopped && report.is_none() {
            out.push(
                t(12., 18.)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("Stopped before it finished."))
                    .into_any_element(),
            );
        }
        out
    }

    /// A subagent's own thread, in place of the main one (`SubagentThread`): its prompt, what it did and its report.
    pub(super) fn render_subagent_own(
        &mut self,
        sub: &Rc<Subagent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let result = self.model.results.get(&sub.id).cloned();
        let meta: Vec<String> = std::iter::once(sub.kind().to_owned())
            .chain(sub.model.iter().cloned())
            .chain(sub.tool_uses_text())
            .collect();
        self.drift.add(17.25 - gpui_line(17.25));
        let mut kids = vec![
            t(11.5, 17.25)
                .text_color(theme::faint())
                .child(meta.join(" \u{b7} "))
                .into_any_element(),
        ];
        if !sub.prompt.is_empty() {
            let said = Said {
                text: &sub.prompt,
                ..Said::default()
            };
            kids.push(user_message(&sub.id, said, &self.drift));
        }
        kids.extend(self.subagent_items(sub, result.as_ref(), true, window, cx));
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .children(kids)
            .into_any_element()
    }

    /// Over a subagent's own thread: the way back, and to its row in the main one (`SubagentBar`).
    pub(super) fn render_subagent_bar(
        &mut self,
        sub: &Rc<Subagent>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let outer: Vec<Rc<Subagent>> = model::lineage(&self.model.subagents, &sub.id)
            .into_iter()
            .skip(1)
            .rev()
            .filter_map(|id| self.model.subagents.get(&id).cloned())
            .collect();
        let back = sub.parent.clone();
        let back_title = if back.is_some() {
            "Back to the subagent that started it"
        } else {
            "Back to the main thread (Esc)"
        };
        let me = sub.id.clone();
        let mut bar = div()
            .flex()
            .h(px(40.))
            .flex_none()
            .items_center()
            .gap(px(6.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(12.))
            .text_size(px(12.5))
            .line_height(px(18.75))
            .child(
                div()
                    .id("subagent-back")
                    .flex_none()
                    .rounded(px(4.))
                    .p(px(4.))
                    .hover(|s| s.bg(white(0.05)))
                    .on_click(cx.listener(move |v, _, _, cx| v.show_subagent(back.clone(), cx)))
                    .tooltip(tooltip::text(back_title))
                    .child(icon(Icon::ArrowLeft, 14., theme::muted()))
                    .a11y(A11yNode::new(A11yRole::Button).title(back_title)),
            )
            .child(
                div()
                    .id("subagent-main")
                    .flex_none()
                    .text_color(theme::muted())
                    .hover(|s| s.text_color(theme::fg()))
                    .on_click(cx.listener(|v, _, _, cx| v.show_subagent(None, cx)))
                    .child(huntaway_a11y::text("Main thread"))
                    .a11y(A11yNode::new(A11yRole::Button)),
            );
        for o in outer {
            let to = o.id.clone();
            bar = bar.child(chevron(12., theme::faint(), false)).child(
                div()
                    .id(id(format!("crumb:{}", o.id)))
                    .min_w_0()
                    .truncate()
                    .text_color(theme::muted())
                    .on_click(cx.listener(move |v, _, _, cx| v.show_subagent(Some(to.clone()), cx)))
                    .child(huntaway_a11y::text(o.title()))
                    .a11y(A11yNode::new(A11yRole::Button)),
            );
        }
        bar.child(chevron(12., theme::faint(), false))
            .child(icon(Icon::Bot, 13., theme::muted()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(sub.title())),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(8.))
                    .child(status_badge(sub, true))
                    .child(
                        t(12., 18.)
                            .id("subagent-reveal")
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .rounded(px(4.))
                            .px(px(6.))
                            .py(px(2.))
                            .text_color(theme::muted())
                            .hover(|s| s.bg(white(0.05)).text_color(theme::fg()))
                            .on_click(cx.listener(move |v, _, _, cx| v.reveal_subagent(&me, cx)))
                            .child(icon(Icon::LocateFixed, 12., theme::muted()))
                            .tooltip(tooltip::text("Show where it is in the main thread"))
                            .child(huntaway_a11y::text("Show in thread"))
                            .a11y(
                                A11yNode::new(A11yRole::Button)
                                    .title("Show where it is in the main thread"),
                            ),
                    ),
            )
            .into_any_element()
    }
}

/// A subagent's state (`SubagentStatusBadge`): running (with what it's doing), its time and a tick, failed, stopped.
pub(super) fn status_badge(s: &Subagent, compact: bool) -> AnyElement {
    let mut row = t(11.5, 17.25).flex().flex_none().items_center().gap(px(6.));
    if s.background {
        row = row.child(
            t(10.5, 15.75)
                .rounded(px(4.))
                .bg(white(0.05))
                .px(px(4.))
                .py(px(1.))
                .text_color(theme::faint())
                .child(huntaway_a11y::text("background")),
        );
    }
    let row = match s.status {
        SubagentStatus::Running if s.awaiting_approval => row.child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_color(theme::status(Status::NeedsAttention))
                .child(huntaway_a11y::text("needs approval"))
                .child(icon(
                    Icon::ShieldQuestion,
                    12.,
                    theme::status(Status::NeedsAttention),
                )),
        ),
        SubagentStatus::Running => row
            .when_some(s.activity.clone().filter(|_| !compact), |d, a| {
                d.child(
                    div()
                        .max_w(px(256.))
                        .truncate()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(a)),
                )
            })
            .child(spinner(12., theme::status(Status::InProgress))),
        SubagentStatus::Completed => row
            .when_some(s.duration(), |d, took| {
                d.child(
                    div()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(took)),
                )
            })
            .child(icon(Icon::Check, 12., tw::emerald_400())),
        SubagentStatus::Failed => row.child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_color(tw::red_400())
                .child(huntaway_a11y::text("failed"))
                .child(icon(Icon::X, 12., tw::red_400())),
        ),
        SubagentStatus::Stopped => row.child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_color(theme::faint())
                .child(huntaway_a11y::text("stopped"))
                .child(icon(Icon::Square, 9., theme::faint())),
        ),
    };
    row.into_any_element()
}
