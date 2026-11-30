//! What a card says of the tasks it was made with (board/Sets.tsx, Fanout.tsx): its place in a set of tasks across
//! repositories ("1 of 3", the lead's with a crown, HE-117), and for tasks made from one prompt with several models,
//! the model it runs with (IA-227). [`card_badges`] is what the card's top line shows of them.

use gpui::{
    AnyElement, App, Entity, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_protocol::domain::{Agent, Task};
use huntaway_widgets::status::card_badge;
use huntaway_widgets::theme;
use huntaway_widgets::{Icon, icon};

use crate::extras::Extras;
use crate::stacks::T;

/// The tasks made from the same prompt as `task`, it among them, in the order they were made (`useFanout`).
pub fn fanout_of<'a>(tasks: impl Iterator<Item = &'a T>, task: &T) -> Vec<&'a T> {
    let Some(f) = task.fanout_id.as_deref() else {
        return vec![];
    };
    let mut out: Vec<&T> = tasks
        .filter(|t| t.host_id == task.host_id && t.fanout_id.as_deref() == Some(f))
        .collect();
    out.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then(a.number.cmp(&b.number))
    });
    out
}

/// What tells each of them apart (`harnessLabels`): its model, and its config when they don't all have the same.
pub fn harness_labels(
    tasks: &[&T],
    config: impl Fn(&Task) -> Option<(String, String, Agent)>,
) -> Vec<String> {
    let configs: Vec<Option<(String, String, Agent)>> = tasks.iter().map(|t| config(t)).collect();
    let mut ids: Vec<String> = configs
        .iter()
        .map(|c| c.as_ref().map_or(String::new(), |c| c.0.clone()))
        .collect();
    ids.dedup();
    let mixed = ids.len() > 1;
    tasks
        .iter()
        .zip(&configs)
        .map(|(t, c)| {
            let model = match (
                t.model.as_deref().filter(|m| !m.is_empty()),
                c.as_ref().map(|c| c.2),
            ) {
                (Some(m), _) => m.to_string(),
                (None, Some(Agent::Codex)) => "Codex's default".into(),
                (None, Some(Agent::Acp)) => "the agent's default".into(),
                (None, _) => "default model".into(),
            };
            match c {
                Some((_, name, _)) if mixed => format!("{model} · {name}"),
                _ => model,
            }
        })
        .collect()
}

/// The set a task is in, it among them: the lead first, then the others in the order they were made (`useSet`).
pub fn set_of<'a>(all: impl Iterator<Item = &'a T> + Clone, task: &T) -> Vec<&'a T> {
    let lead_id = task
        .lead_id
        .clone()
        .flatten()
        .unwrap_or_else(|| task.id.clone());
    let mut rest: Vec<&T> = all
        .clone()
        .filter(|t| {
            t.host_id == task.host_id
                && t.lead_id.clone().flatten().as_deref() == Some(lead_id.as_str())
        })
        .collect();
    rest.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.key.cmp(&b.key)));
    let lead = all
        .into_iter()
        .find(|t| t.id == lead_id && t.host_id == task.host_id);
    lead.into_iter().chain(rest).collect()
}

/// The badges the card of task `id` shows of its set and of the prompt it was made from with others. The model's badge
/// opens the compare view (`FanoutBadge`).
pub fn card_badges(
    this: &Entity<Extras>,
    app: &Entity<crate::app::AppState>,
    id: &str,
    cx: &App,
) -> Vec<AnyElement> {
    let e = this.read(cx);
    let Some(task) = e.board.tasks.get(id) else {
        return vec![];
    };
    let mut out = Vec::new();
    let fanout = fanout_of(e.board.tasks.values(), task);
    if fanout.len() > 1 {
        let config = |t: &Task| {
            let id = t.claude_config_id.as_deref()?;
            e.board
                .claude_configs
                .iter()
                .find(|c| c.id == id)
                .map(|c| (c.id.clone(), c.name.clone(), c.agent))
        };
        let labels = harness_labels(&fanout, config);
        let i = fanout.iter().position(|t| t.id == task.id).unwrap_or(0);
        let others: Vec<String> = fanout
            .iter()
            .enumerate()
            .filter(|(_, t)| t.id != task.id)
            .map(|(k, t)| format!("{} ({})", t.key, labels[k]))
            .collect();
        let title = format!(
            "Made from the same prompt as {}\n\nClick to compare them.",
            others.join(", ")
        );
        let (app, open) = (app.clone(), task.id.clone());
        out.push(
            card_badge()
                .id(SharedString::from(format!("fanout-{}", task.id)))
                .min_w_0()
                .text_color(theme::muted())
                .hover(|s| s.text_color(theme::fg()).underline())
                .tooltip(huntaway_widgets::tooltip::text(title))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    app.read(cx).router.open_compare(&open);
                })
                .child(icon(Icon::Cpu, 11., theme::muted()))
                .child(
                    div()
                        .truncate()
                        .child(huntaway_a11y::text(SharedString::from(labels[i].clone()))),
                )
                .into_any_element(),
        );
    }
    let set = set_of(e.board.tasks.values(), task);
    if set.len() > 1 {
        let lead = task.lead_id.clone().flatten().is_none();
        let place = set
            .iter()
            .position(|t| t.id == task.id)
            .map_or(0, |i| i + 1);
        let color = if lead {
            theme::accent()
        } else {
            theme::muted()
        };
        let names: Vec<String> = set
            .iter()
            .map(|t| {
                let project = t.project_id.as_deref().and_then(|id| {
                    e.board
                        .projects
                        .iter()
                        .find(|p| p.host_id == t.host_id && p.id == id)
                });
                format!(
                    "{}{}{}",
                    e.key_of(t),
                    project
                        .map(|p| format!(" ({})", p.name))
                        .unwrap_or_default(),
                    if t.lead_id.clone().flatten().is_none() {
                        ", the lead"
                    } else {
                        ""
                    }
                )
            })
            .collect();
        let title = format!(
            "{} of tasks across repositories, on one branch: {}",
            if lead {
                "The lead of a set"
            } else {
                "In a set"
            },
            names.join(", ")
        );
        out.push(
            card_badge()
                .id(SharedString::from(format!("set-{}", task.id)))
                .child(huntaway_a11y::open(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Text)
                        .title(title.clone())
                        .attr("data-set", format!("{place} of {}", set.len())),
                ))
                .tooltip(huntaway_widgets::tooltip::text(title))
                .text_color(color)
                .child(icon(
                    if lead { Icon::Crown } else { Icon::Layers },
                    11.,
                    color,
                ))
                .child(huntaway_a11y::text(format!(
                    "{place} of {}{}",
                    set.len(),
                    if lead { " lead" } else { "" }
                )))
                .gap(px(4.))
                .into_any_element(),
        );
    }
    out
}

/// The Set section of a task's details (`SetSection`): the set of tasks across repositories it's in, each with its
/// project and status, to open, the lead marked and this one current, and the branch they share. None in no set.
pub fn set_section(
    task: &T,
    board: &huntaway_client::board::Board,
    router: Option<&huntaway_client::route::Router>,
) -> Option<AnyElement> {
    use huntaway_a11y::{Node, Role};
    use huntaway_widgets::text::TextStyles as _;
    let set = set_of(board.tasks.values(), task);
    if set.len() < 2 {
        return None;
    }
    let key_of = |t: &T| {
        t.project_id
            .as_deref()
            .and_then(|id| {
                board
                    .projects
                    .iter()
                    .find(|p| p.host_id == t.host_id && p.id == id)
            })
            .map_or_else(|| t.key.clone(), |p| format!("{}-{}", p.key, t.number))
    };
    let name_of = |t: &T| {
        t.project_id.as_deref().and_then(|id| {
            board
                .projects
                .iter()
                .find(|p| p.host_id == t.host_id && p.id == id)
                .map(|p| p.name.clone())
        })
    };
    let mut list = div().mx(px(-4.)).flex().flex_col().gap(px(2.));
    for t in &set {
        let key = key_of(t);
        let lead = t.lead_id.clone().flatten().is_none();
        let current = t.id == task.id;
        let title = format!(
            "{key} {}{}",
            t.title,
            if lead {
                " (the set's lead: its agent works in the others' worktrees)"
            } else {
                ""
            }
        );
        let mut node = Node::new(Role::Button)
            .title(title.clone())
            .attr("data-set-task", key.clone());
        if current {
            node = node.attr("aria-current", "true");
        }
        let (open, router) = (t.id.clone(), router.cloned());
        list = list.child(
            div()
                .id(SharedString::from(format!("set-task-{}", t.id)))
                .child(huntaway_a11y::open(node))
                .tooltip(huntaway_widgets::tooltip::text(title))
                .flex()
                .w_full()
                .items_center()
                .gap(px(8.))
                .rounded(px(4.))
                .px(px(4.))
                .py(px(4.))
                .text_px(12.5)
                .cursor_pointer()
                .when(current, |d| d.bg(theme::raised()))
                .hover(|s| s.bg(theme::raised()))
                .on_click(move |_, _, _| {
                    if let Some(r) = &router {
                        r.open_task(&open, None, false);
                    }
                })
                .child(huntaway_widgets::status::status_icon(
                    crate::task::model::widget_status(t.status),
                    13,
                ))
                .child(
                    div()
                        .flex_none()
                        .font_family(theme::MONO)
                        .text_px(11.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(key)),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(
                            name_of(t).unwrap_or_else(|| "Another project".into()),
                        )),
                )
                .when(lead, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.))
                            .text_px(11.)
                            .text_color(theme::accent())
                            .child(icon(Icon::Crown, 11., theme::accent()))
                            .child(huntaway_a11y::text("lead")),
                    )
                })
                .child(
                    div()
                        .w(px(80.))
                        .flex_none()
                        .truncate()
                        .text_right()
                        .text_px(11.5)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(crate::model::status_label(t.status))),
                )
                .when(t.running, |d| {
                    d.child(huntaway_widgets::status::running_dot())
                }),
        );
    }
    let branch = task
        .branch
        .clone()
        .or_else(|| task.set_branch.clone().flatten());
    let right = div()
        .text_px(11.5)
        .text_color(theme::faint())
        .child(huntaway_a11y::text(format!("{} repositories", set.len())))
        .into_any_element();
    let body = div()
        .child(list.a11y(Node::new(Role::Generic).name("The set's tasks")))
        .when_some(branch, |d, b| {
            d.child(
                div()
                    .id("set-branch")
                    .mt(px(4.))
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(4.))
                    .text_px(11.)
                    .text_color(theme::faint())
                    .tooltip(huntaway_widgets::tooltip::text(
                        "The branch the set's tasks share, one in each repository",
                    ))
                    .child(icon(Icon::GitBranch, 11., theme::faint()))
                    .child(
                        div()
                            .truncate()
                            .font_family(theme::MONO)
                            .child(huntaway_a11y::text(b)),
                    ),
            )
        })
        .into_any_element();
    Some(crate::task::section::section("Set", Some(right), Some(body)).into_any_element())
}
