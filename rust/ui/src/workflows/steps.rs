//! What an agent asks to do to a workflow, in its approval card (task/thread/workflowChange.tsx's
//! `WorkflowChangeDetail`): all of a new one, or a change from what it does now, as its steps, each with what it does
//! and where its outcomes go, and an agent step's config and instructions.

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, prelude::*, px, rgb};
use huntaway_protocol::contracts::{WorkflowChange, WorkflowGraph, WorkflowNode, WorkflowView};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::Value;

use super::text::{graph_text, kind_style, node_text, node_title, port_label, trim};

/// A number as JavaScript writes it: `50`, not `50.0`.
pub fn js_number(x: f64) -> String {
    if x.fract() == 0. && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

/// A workflow's graph, as the approval carries it; none when it isn't one.
pub fn graph_of(w: &WorkflowView) -> Option<WorkflowGraph> {
    serde_json::from_value(w.graph.clone()).ok()
}

/// The approval's change, read from its input.
pub fn change_of(input: &Value) -> Option<WorkflowChange> {
    serde_json::from_value(input.clone()).ok()
}

/// The card's line under its title: the reason, or else what the workflow does.
pub fn summary(change: &WorkflowChange) -> Option<String> {
    change
        .reason
        .clone()
        .filter(|r| !r.is_empty())
        .or_else(|| graph_of(&change.workflow).map(|g| graph_text(&g)))
}

/// A box of text that scrolls past 160px (`max-h-40 overflow-auto rounded bg-white/[0.03] px-2 py-1
/// whitespace-pre-wrap`).
fn text_box(node: &str, text: &str) -> AnyElement {
    div()
        .id(gpui::ElementId::Name(format!("text:{node}").into()))
        .mt(px(4.))
        .max_h(px(160.))
        .overflow_y_scroll()
        .rounded(px(4.))
        .bg(theme::white(0.03))
        .px(px(8.))
        .py(px(4.))
        .text_px(12.)
        .text_color(theme::muted())
        .child(huntaway_markdown::select::text("text", text.to_string()))
        .into_any_element()
}

/// A workflow's steps (`WorkflowSteps`), muted for how it is now (`from`).
fn workflow_steps(w: &WorkflowView, from: bool) -> AnyElement {
    let g = graph_of(w);
    let title = |id: &str| {
        g.as_ref()
            .and_then(|g| g.nodes.iter().find(|n| n.id() == id))
            .map_or(id.to_string(), node_title)
    };
    let mut out = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .text_px(12.5)
        .when(from, |d| d.text_color(theme::muted()))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .medium()
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(w.name.clone())),
                )
                .when(!w.enabled, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .rounded(px(4.))
                            .bg(theme::white(0.05))
                            .px(px(6.))
                            .py(px(2.))
                            .text_px(11.)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("Off")),
                    )
                })
                .children(g.as_ref().map(|g| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::faint())
                        .child(graph_text(g))
                })),
        );
    if let Some(g) = &g {
        let mut list = div().flex().flex_col().gap(px(6.));
        for n in &g.nodes {
            let (glyph, tone) = kind_style(n.kind());
            let outs: Vec<String> = g
                .edges
                .iter()
                .filter(|e| e.from == n.id())
                .map(|e| format!("{} → {}", port_label(Some(n), &e.port), title(&e.to)))
                .collect();
            let config = w.configs.iter().find(|c| c.node == n.id());
            let mut item =
                div()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme::alpha(theme::line(), 0.7))
                    .px(px(10.))
                    .py(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_color(tone)
                            .child(div().flex_none().child(icon(glyph, 12., tone)))
                            .child(
                                div()
                                    .flex_none()
                                    .medium()
                                    .text_color(theme::fg())
                                    .child(node_title(n)),
                            )
                            .child(div().min_w_0().truncate().text_color(theme::faint()).child(
                                huntaway_a11y::text(format!("· {}", node_text(n, Some(g)))),
                            )),
                    );
            if let WorkflowNode::Agent(a) = n {
                let who = match config {
                    Some(c) => format!(
                        "{}{}",
                        c.name,
                        match c.agent.as_str() {
                            "codex" => " (Codex)",
                            "acp" => " (ACP)",
                            _ => "",
                        }
                    ),
                    None => "The task's config".into(),
                };
                let mut line = who;
                if let Some(m) = &a.model {
                    line.push_str(&format!(" · {m}"));
                }
                if let Some(e) = &a.effort {
                    line.push_str(&format!(" · {e} effort"));
                }
                if let Some(s) = a.skills.as_ref().filter(|s| !s.is_empty()) {
                    line.push_str(&format!(" · skills: {}", s.join(", ")));
                }
                item = item.child(
                    div()
                        .mt(px(4.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .text_px(12.)
                        .text_color(theme::muted())
                        .child(div().child(huntaway_a11y::text(line)))
                        .when(!trim(&a.prompt).is_empty(), |d| {
                            d.child(text_box(n.id(), &a.prompt))
                        }),
                );
            }
            if let WorkflowNode::SendToTask(s) = n
                && !trim(&s.message).is_empty()
            {
                item = item.child(text_box(n.id(), &s.message));
            }
            if !outs.is_empty() {
                item = item.child(
                    div()
                        .mt(px(4.))
                        .text_px(11.5)
                        .text_color(theme::faint())
                        .child(outs.join("; ")),
                );
            }
            list = list.child(item);
        }
        out = out.child(list);
    }
    out.into_any_element()
}

fn change_label(k: &str) -> &str {
    match k {
        "name" => "Name",
        "graph" => "Steps",
        "enabled" => "On",
        other => other,
    }
}

/// The approval's detail (`WorkflowChangeDetail`).
pub fn change_detail(change: &WorkflowChange) -> AnyElement {
    let w = &change.workflow;
    let op = change.op.as_str();
    let update = op == "update";
    let changes = change.changes.clone().unwrap_or_default();
    let mut out = div().flex().flex_col().gap(px(12.)).text_px(13.);
    if let Some(r) = change.reason.as_ref().filter(|r| !r.is_empty()) {
        out = out.child(
            div()
                .rounded(px(6.))
                .border_l_2()
                .border_color(theme::line_strong())
                .bg(theme::white(0.03))
                .px(px(12.))
                .py(px(8.))
                .text_color(theme::muted())
                .child(huntaway_markdown::select::text("reason", r.clone())),
        );
    }
    if update && let Some(before) = &change.before {
        let mut list = div().flex().flex_col().gap(px(4.));
        for k in &changes {
            let mut row = div().flex().min_w_0().items_center().gap(px(8.)).child(
                div()
                    .flex_none()
                    .rounded(px(4.))
                    .bg(theme::alpha(
                        theme::status(huntaway_widgets::Status::NeedsAttention),
                        0.15,
                    ))
                    .px(px(6.))
                    .py(px(2.))
                    .text_px(11.)
                    .text_color(theme::status(huntaway_widgets::Status::NeedsAttention))
                    .child(change_label(k).to_string()),
            );
            if k == "name" {
                row = row.child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.))
                        .mono()
                        .text_px(12.)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .line_through()
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(before.name.clone())),
                        )
                        .child(
                            div()
                                .flex_none()
                                .child(icon(Icon::ArrowRight, 12., theme::faint())),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(theme::fg())
                                .child(huntaway_a11y::text(w.name.clone())),
                        ),
                );
            }
            if k == "enabled" {
                row = row.child(div().text_px(12.).child(if w.enabled {
                    "Turns it on"
                } else {
                    "Turns it off"
                }));
            }
            list = list.child(row);
        }
        out = out.child(list);
    }
    out = out.child(
        div()
            .rounded(px(6.))
            .border_1()
            .border_color(if op == "delete" {
                theme::alpha(tw::red_500(), 0.3)
            } else {
                theme::alpha(theme::status(huntaway_widgets::Status::NeedsAttention), 0.3)
            })
            .bg(rgb(0x0c0c10))
            .px(px(12.))
            .py(px(8.))
            .when(update, |d| {
                d.child(
                    div()
                        .mb(px(8.))
                        .text_px(12.)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text("As it would be:")),
                )
            })
            .child(workflow_steps(w, false)),
    );
    if update && change.before.is_some() && changes.iter().any(|c| c == "graph") {
        out = out.child(
            div()
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line())
                .px(px(12.))
                .py(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_px(12.)
                        .text_color(theme::muted())
                        .child(icon(Icon::ChevronRight, 12., theme::muted()))
                        .child(huntaway_a11y::text("As it is now")),
                ),
        );
    }
    if op == "create" {
        out = out.child(div().text_color(theme::muted()).child(huntaway_a11y::text("Its agent steps run in threads of their own on the project's tasks, and it can send the tasks' agents messages and move the tasks.")));
    }
    if op == "delete" {
        out = out.child(div().text_color(theme::muted()).child(huntaway_a11y::text(
            "Its runs stop, and their output goes from the tasks' tabs.",
        )));
    }
    out.into_any_element()
}
