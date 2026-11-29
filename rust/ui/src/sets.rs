//! What a card says of the tasks it was made with (board/Sets.tsx, Fanout.tsx): its place in a set of tasks across
//! repositories ("1 of 3", the lead's with a crown, HE-117), and for tasks made from one prompt with several models,
//! the model it runs with (IA-227). [`card_badges`] is what the card's top line shows of them.

use gpui::{
    AnyElement, App, Entity, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};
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
        out.push(
            card_badge()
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
