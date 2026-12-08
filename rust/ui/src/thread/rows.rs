//! The thread's rows (apps/web/src/components/task/thread/ItemList.tsx's `Row`, items.tsx, tools.tsx' `ToolGroup` and
//! `ToolRow`, subagents.tsx), drawn as the React app draws them. Sizes are its CSS pixels.

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, ElementId, Hsla, IntoElement, ParentElement, SharedString, Styled,
    Transformation, Window, div, percentage, prelude::*, px, rgb,
};
use huntaway_a11y::{A11yExt as _, Node as A11yNode, Role as A11yRole};
use huntaway_markdown::inline::Breaks;
use huntaway_markdown::select::{Area, Blocks};
use huntaway_widgets::loading::spinner;
use huntaway_widgets::status::running_dot;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, Status, icon};

use super::ThreadView;
use super::model::{self, Call, FoldedTurn, Row, Subagent, SubagentStatus, ToolResult};
use super::text::{Look, frac_text};
use super::tools::{code_block, is_edit_tool, snap, tool_input, tool_meta};

/// The height GPUI gives a line of `line` px: the nearest whole pixel, a half towards zero.
fn gpui_line(line: f32) -> f32 {
    if line.fract() == 0.5 {
        line.floor()
    } else {
        line.round()
    }
}

/// How many of a group's calls show before "Show N earlier tool calls".
const LIMIT: usize = 6;
/// A tool row: `py-1` round a line of 12.5px on 1.5.
const TOOL_ROW: f32 = 26.75;

/// Text of `size` px on a line of `line` px.
fn t(size: f32, line: f32) -> Div {
    div().text_size(px(size)).line_height(px(line))
}

fn id(s: impl Into<SharedString>) -> ElementId {
    ElementId::Name(s.into())
}

/// Lucide's `ChevronRight`, turned down when `open` (`rotate-90`).
fn chevron(size: f32, color: impl Into<Hsla>, open: bool) -> AnyElement {
    let svg = icon(Icon::ChevronRight, size, color);
    if open {
        svg.with_transformation(Transformation::rotate(percentage(0.25)))
            .into_any_element()
    } else {
        svg.into_any_element()
    }
}

/// `text-[#b9b9c8]`: a tool row's summary.
fn summary_color() -> Hsla {
    rgb(0xb9b9c8).into()
}

/// `bg-panel/60`.
fn panel_60() -> Hsla {
    alpha(theme::panel(), 0.6)
}

/// "1.2k" tokens.
fn tokens(n: f64) -> String {
    if n >= 1000. {
        format!("{:.1}k", n / 1000.)
    } else {
        format!("{n}")
    }
}

/// `toFixed(1)` of seconds: `48.2s`.
fn seconds(ms: f64) -> String {
    format!("{:.1}s", ms / 1000.)
}

/// The board's `duration` (ui/time.tsx): `45s`, `3m 05s`, `1h 05m`, `2d 3h`.
fn duration(ms: f64) -> String {
    let s = (ms / 1000.).floor().max(0.) as i64;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else if s < 86400 {
        format!("{}h {:02}m", s / 3600, (s / 60) % 60)
    } else {
        format!("{}d {}h", s / 86400, (s / 3600) % 24)
    }
}

impl ThreadView {
    /// A row of a conversation.
    pub(super) fn render_row(
        &mut self,
        key: &str,
        row: &Rc<Row>,
        running: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &**row {
            Row::User {
                key: user_key,
                text,
                auto,
                steered,
            } => {
                // G3.5: beside a message that started a turn, rewinding to before it (or that it was rewound).
                let mark = self.rewind_mark(user_key, window, cx);
                match self.render_clicks(user_key, text, cx) {
                    // A message that holds clicks on interactive replies (HE-77): the clicks, then any other text.
                    Some((clicks, rest)) => {
                        user_bubble(user_key, clicks, &rest, *auto, &self.drift, mark)
                    }
                    None => user_message(user_key, text, *auto, *steered, &self.drift, mark),
                }
            }
            Row::Text { key, text } if !text.contains("<a2ui>") => {
                self.markdown(key, text, cx).into_any_element()
            }
            Row::Thinking { key, text } => {
                self.collapsible(format!("think:{key}"), Icon::Brain, "Thinking", text, cx)
            }
            Row::Tools { calls, .. } => self.tool_group(key, calls, running, window, cx),
            Row::Event {
                key,
                level,
                text,
                detail,
            } => self.event_line(key, level, text, detail.as_deref(), cx),
            Row::Html { call, .. } => match self.render_card(key, row, running, window, cx) {
                Some(page) => page,
                // While it runs, or if it failed: its call, as a tool row.
                None => self.tool_group(key, std::slice::from_ref(call), running, window, cx),
            },
            // HE-148: the image, else its call as a tool row (while it runs, or if it failed).
            Row::Image { call, .. } => {
                let narrow = huntaway_widgets::narrow(window);
                crate::images::thread_figure(&self.client, &self.host, call, narrow).unwrap_or_else(
                    || self.tool_group(key, std::slice::from_ref(call), running, window, cx),
                )
            }
            Row::Text { .. }
            | Row::Permission { .. }
            | Row::Question { .. }
            | Row::Quiz { .. }
            | Row::Connection { .. }
            | Row::Suggestions { .. } => self
                .render_card(key, row, running, window, cx)
                .unwrap_or_else(|| div().into_any_element()),
            Row::Result { data, .. } => {
                self.drift.add(17.25 - gpui_line(17.25));
                result_line(data)
            }
            Row::Compact {
                key,
                meta,
                summary,
                result,
            } => self.compact_line(key, meta, summary.as_deref(), result.as_ref(), cx),
            Row::Report { key, data } => self.report(key, data, cx),
        }
    }

    /// A label that opens to show `text` (items.tsx's `Collapsible`): thinking, a subagent's prompt.
    fn collapsible(
        &mut self,
        what: String,
        ico: Icon,
        label: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.open.contains(&what);
        let w = what.clone();
        self.drift.add(18.75 - gpui_line(18.75));
        let body = open.then(|| {
            frac_text(
                text.to_owned(),
                Look::new(theme::SANS, 12.5, 18.75, theme::muted()),
            )
            .drift(&self.drift)
            .selectable(format!("text:{what}"))
        });
        t(12.5, 18.75)
            .child(
                div()
                    .id(id(what))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(theme::faint())
                    .hover(|s| s.text_color(theme::muted()))
                    .on_click(cx.listener(move |v, _, _, cx| v.toggle(w.clone(), cx)))
                    .child(icon(ico, 13., theme::faint()))
                    .child(huntaway_a11y::text(label.to_owned()))
                    .child(chevron(12., theme::faint(), open))
                    .a11y(A11yNode::new(A11yRole::Button)),
            )
            .when_some(body, |d, body| {
                d.child(
                    div()
                        .mt(px(6.))
                        .border_l_2()
                        .border_color(theme::line())
                        .pl(px(12.))
                        .child(body),
                )
            })
            .into_any_element()
    }

    /// A notice of the board's (items.tsx's `EventLine`), its detail opened under it.
    fn event_line(
        &mut self,
        key: &str,
        level: &str,
        text: &str,
        detail: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let what = format!("event:{key}");
        let open = self.open.contains(&what);
        let color: Hsla = match level {
            "error" => tw::red_400().into(),
            "warn" => tw::amber_400().into(),
            _ => theme::faint().into(),
        };
        let mark = if level == "error" {
            icon(Icon::CircleAlert, 12., color).into_any_element()
        } else {
            div()
                .flex_none()
                .size(px(4.))
                .rounded_full()
                .bg(color)
                .into_any_element()
        };
        let w = what.clone();
        t(12., 18.)
            .child(
                div()
                    .id(id(what))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(color)
                    .when(detail.is_some(), |d| {
                        d.hover(|s| s.text_color(theme::muted()))
                            .on_click(cx.listener(move |v, _, _, cx| v.toggle(w.clone(), cx)))
                    })
                    .child(mark)
                    // A button's text, centred, wrapping in what's left of the row.
                    .child(
                        div().min_w_0().child(
                            frac_text(
                                text.to_owned(),
                                Look::new(theme::SANS, 12., 18., color).center().normal(),
                            )
                            .drift(&self.drift),
                        ),
                    )
                    .when(detail.is_some(), |d| d.child(chevron(11., color, open))),
            )
            .when_some(detail.filter(|_| open), |d, detail| {
                d.child(div().mt(px(6.)).child(code_block(
                    format!("detail:{key}"),
                    detail,
                    320.,
                    level == "error",
                    Some(&self.drift),
                )))
            })
            .into_any_element()
    }

    /// A compaction (items.tsx's `CompactLine`), its summary opened under it.
    fn compact_line(
        &mut self,
        key: &str,
        meta: &model::CompactMeta,
        summary: Option<&str>,
        result: Option<&model::ResultData>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let what = format!("compact:{key}");
        let open = self.open.contains(&what);
        let mut bits = vec![];
        if let Some(pre) = meta.pre_tokens {
            bits.push(match meta.post_tokens {
                Some(post) => format!("{} \u{2192} {} tokens", tokens(pre), tokens(post)),
                None => format!("{} tokens", tokens(pre)),
            });
        }
        if let Some(ms) = result.and_then(|r| r.duration_ms) {
            bits.push(seconds(ms));
        }
        if let Some(c) = result.and_then(|r| r.total_cost_usd) {
            bits.push(format!("${c:.3}"));
        }
        let label = if meta.trigger.as_deref() == Some("auto") {
            "Context full, conversation compacted"
        } else {
            "Conversation compacted"
        };
        let text: String = std::iter::once(label.to_owned())
            .chain(bits.iter().map(|b| format!(" \u{b7} {b}")))
            .collect();
        let w = what.clone();
        let summary_md = summary
            .filter(|_| open)
            .map(|s| self.markdown(&format!("compact:{key}"), s, cx));
        t(12., 18.)
            .child(
                div()
                    .id(id(what))
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .text_color(theme::faint())
                    .when(summary.is_some(), |d| {
                        d.hover(|s| s.text_color(theme::muted()))
                            .on_click(cx.listener(move |v, _, _, cx| v.toggle(w.clone(), cx)))
                    })
                    .child(div().h(px(1.)).flex_1().bg(theme::line()))
                    .child(icon(Icon::Layers, 12., theme::faint()))
                    .child(huntaway_a11y::text(text))
                    .when(summary.is_some(), |d| {
                        d.child(chevron(11., theme::faint(), open))
                    })
                    .child(div().h(px(1.)).flex_1().bg(theme::line())),
            )
            .when_some(summary_md, |d, md| {
                d.child(
                    div()
                        .mt(px(8.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::line())
                        .bg(panel_60())
                        .px(px(12.))
                        .py(px(8.))
                        .child(md),
                )
            })
            .into_any_element()
    }

    /// A routine's report in the assistant's thread (ItemList.tsx's `RoutineReport`).
    fn report(
        &mut self,
        key: &str,
        data: &model::ReportData,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let outcome = data.outcome.clone().unwrap_or_else(|| "reported".into());
        let border: Hsla = match outcome.as_str() {
            "failed" => alpha(tw::red_500(), 0.3),
            "asked" => alpha(theme::status(Status::NeedsAttention), 0.4),
            _ => theme::line().into(),
        };
        let says = match outcome.as_str() {
            "reported" => "reported".to_owned(),
            "failed" => "failed".to_owned(),
            "asked" => "is waiting for you".to_owned(),
            o => o.to_owned(),
        };
        let body = if outcome == "reported" {
            self.markdown(
                &format!("report:{key}"),
                data.text.as_deref().unwrap_or(""),
                cx,
            )
            .into_any_element()
        } else {
            t(13., 19.5)
                .text_color(theme::muted())
                .child(
                    frac_text(
                        data.text.clone().unwrap_or_default(),
                        Look::new(theme::SANS, 13., 19.5, theme::muted()),
                    )
                    .drift(&self.drift)
                    .selectable(format!("report:{key}")),
                )
                .into_any_element()
        };
        div()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .px(px(14.))
            .py(px(10.))
            .child(
                t(12., 18.)
                    .mb(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(theme::muted())
                    .child(icon(Icon::Repeat, 12., theme::muted()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(huntaway_a11y::text(format!(
                                "Routine {} {says}",
                                data.automation.as_deref().unwrap_or("?")
                            ))),
                    )
                    .when_some(
                        data.key.clone().zip(data.task_id.clone()),
                        |d, (k, task_id)| {
                            let router = self.router.clone();
                            d.child(
                                div()
                                    .id(SharedString::from(format!("report-open-{key}")))
                                    .ml_auto()
                                    .flex_none()
                                    .mono()
                                    .text_color(theme::faint())
                                    .hover(|s| s.text_color(theme::fg()).underline())
                                    .cursor_pointer()
                                    .on_click(move |_, _, _| {
                                        if let Some(r) = &router {
                                            r.open_task_modal(&task_id);
                                        }
                                    })
                                    .child(k.clone())
                                    .a11y(
                                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                            .text(k)
                                            .title("Open its thread"),
                                    ),
                            )
                        },
                    ),
            )
            .child(body)
            .a11y(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                    .attr("data-testid", "routine-report"),
            )
            .into_any_element()
    }

    /// A group of tool calls (tools.tsx's `ToolGroup`): its last six, and a button for the ones before.
    fn tool_group(
        &mut self,
        key: &str,
        calls: &[Rc<Call>],
        running: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let what = format!("group:{key}");
        let expanded = self.open.contains(&what);
        let hidden = calls.len().saturating_sub(LIMIT);
        let visible: &[Rc<Call>] = if expanded || hidden == 0 {
            calls
        } else {
            &calls[hidden..]
        };
        let button = !expanded && hidden > 0;
        // Each row as tall as Chromium snaps it where it is: 26.75px rows drift a pixel every four otherwise. Where is
        // known as it's drawn: the rows above it, opened or not, have added what their boxes leave out.
        div()
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line())
            .bg(panel_60())
            .py(px(4.))
            .when(button, |d| {
                let w = what.clone();
                d.child(
                    div().h(px(26.)).flex().items_center().child(
                        t(12., 18.)
                            .id(id(what.clone()))
                            .px(px(12.))
                            .py(px(4.))
                            .text_color(theme::faint())
                            .hover(|s| s.text_color(theme::muted()))
                            .on_click(cx.listener(move |v, _, _, cx| v.toggle(w.clone(), cx)))
                            .child(huntaway_a11y::text(format!(
                                "Show {hidden} earlier tool call{}",
                                if hidden > 1 { "s" } else { "" }
                            )))
                            .a11y(A11yNode::new(A11yRole::Button)),
                    ),
                )
            })
            .children(visible.iter().map(|c| {
                let at = self.drift.now();
                let h = snap(at + TOOL_ROW) - snap(at);
                self.drift.add(TOOL_ROW - h);
                match self.model.subagents.get(&c.id).cloned() {
                    Some(sub) => self.subagent_row(c, &sub, h, window, cx),
                    None => self.tool_row(c, running, h, cx),
                }
            }))
            .into_any_element()
    }

    /// A tool call's row (tools.tsx's `PlainToolRow`): what it did, and its input and result opened under it.
    fn tool_row(
        &mut self,
        call: &Rc<Call>,
        running: bool,
        height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let what = format!("tool:{}", call.id);
        let open = self.open.contains(&what);
        let m = tool_meta(&call.name, &call.input, self.cwd.as_deref());
        let pending = call.result.is_none();
        let error = call.result.as_ref().is_some_and(|r| r.is_error);
        let w = what.clone();
        div()
            .child(
                div()
                    .id(id(what))
                    .flex()
                    .w_full()
                    .h(px(height))
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(4.))
                    .px(px(8.))
                    .text_size(px(12.5))
                    .line_height(px(18.75))
                    .hover(|s| s.bg(white(0.03)))
                    .on_click(cx.listener(move |v, _, _, cx| v.toggle(w.clone(), cx)))
                    .child(chevron(12., theme::faint(), open))
                    .child(icon(m.icon, 13., theme::muted()))
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(m.label)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .mono()
                            .text_size(px(12.))
                            .text_color(summary_color())
                            // White space collapsed, as a browser shows it.
                            .child(huntaway_a11y::text(
                                m.summary.split_whitespace().collect::<Vec<_>>().join(" "),
                            )),
                    )
                    .child(div().ml_auto().flex_none().flex().map(|d| {
                        if pending && running {
                            d.child(spinner(12., theme::status(Status::InProgress)))
                        } else if error {
                            d.child(icon(Icon::X, 12., tw::red_400()))
                        } else {
                            d
                        }
                    }))
                    .a11y(A11yNode::new(A11yRole::Button).expanded(open)),
            )
            .when(open, |d| {
                let result = call
                    .result
                    .as_ref()
                    .filter(|r| !is_edit_tool(&call.name) || r.is_error);
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .pl(px(28.))
                        .pr(px(8.))
                        .pb(px(8.))
                        .child(tool_input(&call.id, &call.name, &call.input, &self.drift))
                        .when_some(result, |d, r| {
                            d.child(code_block(
                                format!("{}-out", call.id),
                                &r.content,
                                320.,
                                r.is_error,
                                Some(&self.drift),
                            ))
                        }),
                )
            })
            .a11y(A11yNode::new(A11yRole::Generic).attr("data-tool-row", ""))
            .into_any_element()
    }

    /// A subagent's call among the tool calls (subagents.tsx's `SubagentRow`): opened, what it did under it.
    fn subagent_row(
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
        div()
            .rounded(px(4.))
            .relative()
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
                            .child(icon(Icon::Maximize2, 12., theme::faint()))
                            .a11y(
                                A11yNode::new(A11yRole::Button)
                                    .name("Open subagent thread")
                                    .title("Open subagent thread"),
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
            let key = format!("prompt:{}", sub.id);
            kids.push(user_message(
                &key,
                &sub.prompt,
                false,
                false,
                &self.drift,
                None,
            ));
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
                    .child(icon(Icon::ArrowLeft, 14., theme::muted()))
                    .a11y(
                        A11yNode::new(A11yRole::Button)
                            .name("Back")
                            .title("Back (Esc)"),
                    ),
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
                            .child(huntaway_a11y::text("Show in thread"))
                            .a11y(A11yNode::new(A11yRole::Button)),
                    ),
            )
            .into_any_element()
    }

    /// A finished turn folded into one row (items.tsx's `FoldedTurnRow`).
    pub(super) fn render_folded(
        &mut self,
        turn: &Rc<FoldedTurn>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let what = format!("turn:{}", turn.at);
        let open = self.open.contains(&what);
        let result = turn.result.as_ref();
        let worked = result.and_then(model::worked_ms);
        let steps = turn.calls.len();
        let error =
            result.is_some_and(|r| !r.interrupted && (r.is_error || r.subtype != "success"));
        let mut bits = vec![match (result, worked) {
            (None, _) if self.running() => "Working".to_owned(),
            (_, Some(ms)) => format!("Worked for {}", duration(ms)),
            _ => "Worked".to_owned(),
        }];
        bits.push(format!("{steps} step{}", if steps == 1 { "" } else { "s" }));
        if let Some(c) = result.and_then(|r| r.total_cost_usd) {
            bits.push(format!("${c:.3}"));
        }
        let w = what.clone();
        let dot = |c: Hsla, what: &'static str, title: &'static str| {
            div().flex_none().size(px(6.)).rounded_full().bg(c).a11y(
                A11yNode::new(A11yRole::Text)
                    .attr("data-dot", what)
                    .title(title),
            )
        };
        self.drift.add(18.75 - gpui_line(18.75));
        t(12.5, 18.75)
            .id(id(what))
            .flex()
            .max_w_full()
            .items_center()
            .gap(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line())
            .bg(panel_60())
            .px(px(12.))
            .py(px(4.))
            .text_color(theme::muted())
            .hover(|s| s.text_color(theme::fg()))
            .on_click(cx.listener(move |v, _, _, cx| v.toggle(w.clone(), cx)))
            .when(turn.waited, |d| {
                d.child(dot(
                    tw::amber_400().into(),
                    "waited",
                    "A step waited for approval",
                ))
            })
            .when(turn.failed, |d| {
                d.child(dot(
                    tw::red_400().into(),
                    "failed",
                    "A step failed or was refused",
                ))
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(huntaway_a11y::text(bits.join(" \u{b7} ")))
                    .map(|d| {
                        if result.is_some_and(|r| r.interrupted) {
                            d.child(huntaway_a11y::text(" \u{b7} Interrupted"))
                        } else if error {
                            d.child(div().text_color(tw::red_400()).child(huntaway_a11y::text(
                                format!(
                                    " \u{b7} Ended: {}",
                                    result.map_or("error", |r| if r.subtype.is_empty() {
                                        "error"
                                    } else {
                                        &r.subtype
                                    })
                                ),
                            )))
                        } else {
                            d
                        }
                    }),
            )
            .child(chevron(12., theme::faint(), open))
            .a11y(
                A11yNode::new(A11yRole::Button)
                    .attr("data-folded-turn", "")
                    .expanded(open)
                    .title(if open {
                        "Fold the steps"
                    } else {
                        "Show the steps"
                    }),
            )
            .into_any_element()
    }

    /// The agent's reply as it streams in, as plain text, a paragraph each (Thread.tsx's `StreamingText`).
    pub(super) fn render_streaming(&self) -> AnyElement {
        let text = self.preview.clone().unwrap_or_default();
        let paras: Vec<String> = split_paragraphs(&text);
        // Each line a block of its text, a paragraph's first after a blank line.
        let lines = paras
            .iter()
            .flat_map(|p| {
                p.split('\n')
                    .enumerate()
                    .map(|(i, l)| (l.to_owned().into(), if i == 0 { "\n\n" } else { "\n" }))
            })
            .collect();
        let area = Area::new("streaming", Rc::new(Blocks(lines)));
        let look = Look::new(theme::SANS, 14., 24., theme::fg()).breaks(Breaks::Always);
        let mut first = 0;
        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .children(paras.into_iter().map(|p| {
                let at = first;
                first += p.split('\n').count();
                frac_text(p, look.clone()).part_of(&area, at)
            }));
        area.wrap(body).into_any_element()
    }

    /// "Working…" while the agent works, or what it waits on.
    pub(super) fn render_working(&self) -> AnyElement {
        self.drift.add(18.75 - gpui_line(18.75));
        let row = t(12.5, 18.75)
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(theme::muted());
        match self.task.as_ref().and_then(|t| t.agent_wait.as_ref()) {
            Some(wait) => {
                let reason = wait.reason.as_deref().filter(|r| !r.is_empty());
                let text = match reason {
                    Some(r) => format!("Waiting: {r}"),
                    None => "Waiting\u{2026}".to_owned(),
                };
                row.child(icon(Icon::Hourglass, 12., theme::muted()))
                    .child(huntaway_a11y::text(text))
                    .into_any_element()
            }
            None => row
                .child(running_dot())
                .child(huntaway_a11y::text("Working\u{2026}"))
                .into_any_element(),
        }
    }

    /// Why the thread can't be shown, and the way to try again.
    pub(super) fn render_notice(&self, why: &str, cx: &mut Context<Self>) -> AnyElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .child(
                t(12.5, 18.75)
                    .w_full()
                    .max_w(px(super::COLUMN))
                    .px(px(super::pads(self.narrow).0))
                    .pt(px(super::pads(self.narrow).1))
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(why.to_owned())),
            )
            .child(
                t(12., 18.).pt(px(20.)).text_color(theme::faint()).child(
                    div()
                        .id("retry")
                        .hover(|s| s.text_color(theme::muted()))
                        .on_click(cx.listener(|v, _, _, _| {
                            if let Some(h) = &v.handle {
                                h.thread.reload();
                            }
                        }))
                        .child(huntaway_a11y::text("Couldn't load the thread. Try again"))
                        .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button)),
                ),
            )
            .into_any_element()
    }

    /// "Load earlier messages", or that they're loading.
    pub(super) fn render_older(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let body = if self.thread.loading {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(spinner(12., theme::faint()))
                .child(huntaway_a11y::text("Loading earlier messages\u{2026}"))
                .into_any_element()
        } else {
            div()
                .id("older")
                .hover(|s| s.text_color(theme::muted()))
                .on_click(cx.listener(|v, _, _, cx| {
                    v.older_failed = false;
                    v.load_older(cx);
                }))
                .child(huntaway_a11y::text(if self.older_failed {
                    "Couldn't load earlier messages. Try again"
                } else {
                    "Load earlier messages"
                }))
                .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button))
                .into_any_element()
        };
        t(12., 18.)
            .w_full()
            .flex()
            .justify_center()
            .pt(px(20.))
            .text_color(theme::faint())
            .child(body)
            .into_any_element()
    }
}

/// The streamed text's paragraphs: split at blank lines.
fn split_paragraphs(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut newlines = 0;
    for ch in text.chars() {
        if ch == '\n' {
            newlines += 1;
            continue;
        }
        if newlines >= 2 {
            out.push(std::mem::take(&mut cur));
        } else if newlines == 1 {
            cur.push('\n');
        }
        newlines = 0;
        cur.push(ch);
    }
    if newlines == 1 {
        cur.push('\n');
    }
    out.push(cur);
    if newlines >= 2 {
        out.push(String::new());
    }
    out
}

/// A user's message (ItemList.tsx's `user` row): a bubble on the right; an automatic one muted, in italics.
fn user_message(
    key: &str,
    text: &str,
    auto: bool,
    steered: bool,
    drift: &super::text::Drift,
    mark: Option<AnyElement>,
) -> AnyElement {
    let _ = steered;
    div()
        .group("user-row")
        .flex()
        .justify_end()
        .children(mark)
        .child(
            div()
                .max_w(gpui::relative(0.85))
                .rounded(px(16.))
                .rounded_br(px(6.))
                .border_1()
                .px(px(14.))
                .py(px(8.))
                .map(|d| {
                    if auto {
                        d.border_color(theme::line())
                    } else {
                        d.border_color(theme::line_strong()).bg(theme::raised())
                    }
                })
                .child(
                    frac_text(
                        text.to_owned(),
                        Look::new(
                            theme::SANS,
                            13.5,
                            20.25,
                            if auto { theme::muted() } else { theme::fg() },
                        )
                        .italic(auto)
                        .breaks(Breaks::Narrow),
                    )
                    .drift(drift)
                    .selectable(format!("user:{key}")),
                ),
        )
        .into_any_element()
}

/// A user's message whose text is `head` (the clicks on interactive replies in it) and then `rest`.
fn user_bubble(
    key: &str,
    head: AnyElement,
    rest: &str,
    auto: bool,
    drift: &super::text::Drift,
    mark: Option<AnyElement>,
) -> AnyElement {
    let rest = rest.trim();
    div()
        .group("user-row")
        .flex()
        .justify_end()
        .children(mark)
        .child(
            t(13.5, 20.25)
                .max_w(gpui::relative(0.85))
                .rounded(px(16.))
                .rounded_br(px(6.))
                .border_1()
                .px(px(14.))
                .py(px(8.))
                .map(|d| {
                    if auto {
                        d.border_color(theme::line()).text_color(theme::muted())
                    } else {
                        d.border_color(theme::line_strong()).bg(theme::raised())
                    }
                })
                .child(head)
                .when(!rest.is_empty(), |d| {
                    d.child(
                        div().mt(px(6.)).child(
                            frac_text(
                                rest.to_owned(),
                                Look::new(theme::SANS, 13.5, 20.25, theme::fg())
                                    .breaks(Breaks::Narrow),
                            )
                            .drift(drift)
                            .selectable(format!("user:{key}")),
                        ),
                    )
                }),
        )
        .into_any_element()
}

/// A turn's end (items.tsx's `ResultLine`): how long it took, its turns and cost, between two lines.
fn result_line(data: &model::ResultData) -> AnyElement {
    let mut bits = vec![];
    if let Some(ms) = data.duration_ms {
        bits.push(seconds(ms));
    }
    if let Some(n) = data.num_turns {
        bits.push(format!("{n} turn{}", if n == 1. { "" } else { "s" }));
    }
    if let Some(c) = data.total_cost_usd {
        bits.push(format!("${c:.3}"));
    }
    let error = !data.interrupted && (data.is_error || data.subtype != "success");
    let said = if data.interrupted {
        "Interrupted".to_owned()
    } else if error {
        format!(
            "Ended: {}",
            if data.subtype.is_empty() {
                "error"
            } else {
                &data.subtype
            }
        )
    } else {
        "Turn complete".to_owned()
    };
    let color: Hsla = if error {
        tw::red_400().into()
    } else {
        theme::faint().into()
    };
    t(11.5, 17.25)
        .flex()
        .items_center()
        .gap(px(8.))
        .text_color(color)
        .child(div().h(px(1.)).flex_1().bg(theme::line()))
        .child(huntaway_a11y::text(format!(
            "{said} \u{b7} {}",
            bits.join(" \u{b7} ")
        )))
        .child(div().h(px(1.)).flex_1().bg(theme::line()))
        .into_any_element()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_streamed_text_at_blank_lines() {
        assert_eq!(split_paragraphs("a\nb\n\nc"), ["a\nb", "c"]);
        assert_eq!(split_paragraphs("a\n\n\nb"), ["a", "b"]);
        assert_eq!(duration(65_000.), "1m 05s");
        assert_eq!(tokens(1234.), "1.2k");
    }
}
