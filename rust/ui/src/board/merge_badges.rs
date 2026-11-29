//! A card's badges of where its work merges (HE-141): what it merges into and what merges into it
//! (board/MergesInto.tsx's `MergesIntoBadge`, `IncomingBadge`), and the model a task made from one prompt with others
//! runs with (board/Fanout.tsx's `FanoutBadge`). The task view's sections of the same are in task::merges.

use gpui::{
    AnyElement, App, Hsla, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::board::Board;
use huntaway_protocol::domain::{AgentConfig, Project, Resolution, Status, TaskKind};

use super::card::CardEnv;
use super::reads::{st_attention, st_done};
use crate::model::{self, HTask};
use crate::parts::icon;
use huntaway_widgets::theme;

/// Done as merged: closed with no resolution, or as done (`isMerged`).
pub fn is_merged(t: &HTask) -> bool {
    t.status == Status::Done && t.resolution.is_none_or(|r| r == Resolution::Done)
}

fn project_of<'a>(board: &'a Board, t: &HTask) -> Option<&'a Project> {
    let id = t.project_id.as_deref()?;
    board
        .projects
        .iter()
        .find(|p| p.id == id && p.host_id == t.host_id)
        .map(|p| &*p.item)
}

/// "SHOP-3".
pub fn key_of(board: &Board, t: &HTask) -> String {
    format!(
        "{}-{}",
        model::key_prefix(t, project_of(board, t)),
        t.number
    )
}

/// How a task's status reads in a list of them (`statusLabel`): merged, closed, or its column.
pub fn status_word(t: &HTask) -> String {
    if is_merged(t) {
        "merged".into()
    } else if t.status == Status::Done {
        "closed".into()
    } else {
        model::status_label(t.status).into()
    }
}

/// Where the task it merges into stands (`useTargetState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    None,
    Open,
    Merged,
    Closed,
    Deleted,
}

/// The first task `t`'s work goes to that isn't merged (`firstTargetId`).
pub fn first_target(board: &Board, t: &HTask) -> Option<String> {
    let mut at = t.clone();
    for _ in 0..16 {
        let next = at.merges_into.clone()?;
        match board.tasks.get(&next) {
            Some(n) if is_merged(n) => at = n.clone(),
            _ => return Some(next),
        }
    }
    None
}

/// Where it stands, and the task that holds its merge (closed or deleted).
pub fn target_state(board: &Board, t: &HTask) -> (Target, Option<String>) {
    if t.merges_into.is_none() {
        return (Target::None, None);
    }
    let Some(gone) = first_target(board, t) else {
        return (Target::Merged, None);
    };
    let st = match board.tasks.get(&gone) {
        None => Target::Deleted,
        Some(g) if g.status == Status::Done => Target::Closed,
        Some(_) => Target::Open,
    };
    (st, Some(gone))
}

/// The tasks merging into task `id`, done ones too, in number order (`useIncoming`).
pub fn incoming(board: &Board, id: &str) -> Vec<HTask> {
    let mut v: Vec<HTask> = board
        .tasks
        .values()
        .filter(|t| t.kind == TaskKind::Task && t.merges_into.as_deref() == Some(id))
        .cloned()
        .collect();
    v.sort_by_key(|t| t.number);
    v
}

/// The open tasks whose work goes to task `id` (`reachingOf`): those merging into it that aren't done, and those
/// merging into one of its merged ones, and so on.
pub fn reaching(board: &Board, id: &str) -> Vec<HTask> {
    let mut out = vec![];
    let mut seen = std::collections::HashSet::from([id.to_string()]);
    fn walk(
        board: &Board,
        to: &str,
        depth: usize,
        seen: &mut std::collections::HashSet<String>,
        out: &mut Vec<HTask>,
    ) {
        if depth > 16 {
            return;
        }
        for t in incoming(board, to) {
            if !seen.insert(t.id.clone()) {
                continue;
            }
            if t.status != Status::Done {
                out.push(t);
            } else if is_merged(&t) {
                walk(board, &t.id, depth + 1, seen, out);
            }
        }
    }
    walk(board, id, 0, &mut seen, &mut out);
    out
}

/// A badge on a card's top line (`CARD_BADGE`), or with words in a list row.
fn badge(color: impl Into<Hsla>) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .whitespace_nowrap()
        .text_color(color)
}

/// `MergesIntoBadge` and `IncomingBadge`.
pub fn merges_badges(t: &HTask, env: &CardEnv, compact: bool) -> Vec<AnyElement> {
    let mut out = vec![];
    out.extend(merges_into_badge(t, env, compact));
    out.extend(incoming_badge(t, env, compact));
    out
}

fn merges_into_badge(t: &HTask, env: &CardEnv, compact: bool) -> Option<AnyElement> {
    let into = t.merges_into.clone()?;
    let board = &env.board;
    let target = board.tasks.get(&into);
    let (st, gone_id) = target_state(board, t);
    let gone = gone_id.as_ref().and_then(|g| board.tasks.get(g));
    let merged = t.status == Status::Done && is_merged(t);
    if t.status == Status::Done && !merged {
        return None;
    }
    let held = !merged && matches!(st, Target::Closed | Target::Deleted);
    let key = target.map(|x| key_of(board, x));
    let wide = !compact || env.wide;
    // "SHOP-12", or "12" on a narrow card.
    let short = target.map(|x| {
        if wide {
            key_of(board, x)
        } else {
            x.number.to_string()
        }
    });
    let label = if merged {
        format!(
            "{}{}",
            if wide { "merged into " } else { "" },
            short.clone().unwrap_or_else(|| "a deleted task".into())
        )
    } else if held {
        if st == Target::Deleted {
            "target deleted".into()
        } else {
            let k = match (gone, target) {
                (Some(g), Some(x)) if g.id != x.id => key_of(board, g),
                _ => short.clone().unwrap_or_default(),
            };
            format!("{k} closed")
        }
    } else {
        format!("→ {}", short.clone().unwrap_or_default())
    };
    let title_of = |x: Option<&HTask>| x.map(|x| x.title.clone()).unwrap_or_default();
    let title = if merged {
        format!(
            "Merged into {}{}",
            key.clone()
                .unwrap_or_else(|| "a task that's since been deleted".into()),
            target.map_or(String::new(), |x| format!(" ({})", x.title))
        )
    } else if held {
        if st == Target::Deleted {
            "The task this one merges into was deleted: its merge waits until you choose where it goes now (in its sidebar)".into()
        } else {
            format!(
                "{}, which this merges into{}, was closed without being merged: its merge waits until you choose where it goes now (in its sidebar)",
                gone.map_or(key.clone().unwrap_or_default(), |g| format!(
                    "{} ({})",
                    key_of(board, g),
                    g.title
                )),
                match (gone, target) {
                    (Some(g), Some(x)) if g.id != x.id =>
                        format!(" by way of {}", key.clone().unwrap_or_default()),
                    _ => String::new(),
                }
            )
        }
    } else if st == Target::Merged {
        format!(
            "Merges into {} ({}), which is merged: it goes where that went",
            key.clone().unwrap_or_default(),
            title_of(target)
        )
    } else {
        format!(
            "Merges into {}'s branch ({}) rather than the base branch",
            key.clone().unwrap_or_default(),
            title_of(target)
        )
    };
    let color: Hsla = if merged {
        st_done()
    } else if held {
        st_attention()
    } else {
        theme::muted().into()
    };
    let class = format!(
        "{} hover:underline {}",
        if compact {
            "flex shrink-0 items-center gap-1 whitespace-nowrap"
        } else {
            "flex items-center gap-1"
        },
        if merged {
            "text-st-done"
        } else if held {
            "text-st-attention"
        } else {
            "text-muted"
        }
    );
    let (app, open) = (env.app.clone(), target.map(|x| x.id.clone()));
    Some(
        badge(color)
            .id(SharedString::from(format!("merges-into-{}", t.id)))
            .cursor_pointer()
            .hover(|s| s.underline())
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                if let Some(id) = &open {
                    app.update(cx, |a, cx| a.open_task(id, cx));
                }
            })
            .child(icon("git-merge", 11., color))
            .child(huntaway_a11y::text(label))
            .a11y(Node::new(Role::Button).title(title).attr("class", class))
            .into_any_element(),
    )
}

fn incoming_badge(t: &HTask, env: &CardEnv, compact: bool) -> Option<AnyElement> {
    let board = &env.board;
    let list = incoming(board, &t.id);
    if list.is_empty() {
        return None;
    }
    let done = list.iter().filter(|x| is_merged(x)).count();
    let total = list.len();
    let color: Hsla = if done == total {
        st_done()
    } else {
        theme::muted().into()
    };
    let title = format!(
        "Merging into this task's branch:\n{}",
        list.iter()
            .map(|x| format!("{} {} ({})", key_of(board, x), x.title, status_word(x)))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let words = !compact || env.wide;
    Some(
        badge(color)
            .child(icon("git-merge", 11., color))
            .child(huntaway_a11y::text(format!("{done}/{total}")))
            .when(words, |d| d.child(huntaway_a11y::text(" merged")))
            .a11y(Node::new(Role::Text).title(title))
            .into_any_element(),
    )
}

/// The config a task runs with (`taskConfig`): its own, else its profile's first.
pub fn config_of<'a>(board: &'a Board, t: &HTask) -> Option<&'a AgentConfig> {
    let config = |id: &str| {
        board
            .claude_configs
            .iter()
            .find(|c| c.host_id == t.host_id && c.id == id)
            .map(|c| &*c.item)
    };
    if let Some(id) = t.claude_config_id.as_deref() {
        return config(id);
    }
    if t.session_id.is_some() {
        return None;
    }
    board
        .profiles
        .iter()
        .find(|p| p.host_id == t.host_id && p.id == t.profile_id)
        .and_then(|p| p.claude_config_ids.iter().find_map(|id| config(id)))
}

/// The tasks made from the same prompt as `t`, it among them, in the order they were made (`useFanout`).
pub fn fanout(board: &Board, t: &HTask) -> Vec<HTask> {
    let Some(f) = t.fanout_id.as_deref() else {
        return vec![];
    };
    let mut v: Vec<HTask> = board
        .tasks
        .values()
        .filter(|x| x.host_id == t.host_id && x.fanout_id.as_deref() == Some(f))
        .cloned()
        .collect();
    v.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then(a.number.cmp(&b.number))
    });
    v
}

/// What tells each of them apart: its model, and its config when they don't all have the same (`harnessLabels`).
pub fn harness_labels(board: &Board, tasks: &[HTask]) -> Vec<String> {
    let configs: Vec<Option<&AgentConfig>> = tasks.iter().map(|t| config_of(board, t)).collect();
    let ids: std::collections::HashSet<String> = configs
        .iter()
        .map(|c| c.map(|c| c.id.clone()).unwrap_or_default())
        .collect();
    let mixed = ids.len() > 1;
    tasks
        .iter()
        .zip(&configs)
        .map(|(t, c)| {
            let agent = c
                .and_then(|c| serde_json::to_value(c.agent).ok())
                .and_then(|v| v.as_str().map(str::to_owned));
            let model = t.model.clone().unwrap_or_else(|| {
                match agent.as_deref() {
                    Some("codex") => "Codex's default",
                    Some("acp") => "the agent's default",
                    _ => "default model",
                }
                .into()
            });
            match c {
                Some(c) if mixed => format!("{model} · {}", c.name),
                _ => model,
            }
        })
        .collect()
}

/// `FanoutBadge`: the model it runs with; opens the compare view.
pub fn fanout_badge(t: &HTask, env: &CardEnv) -> Option<AnyElement> {
    let tasks = fanout(&env.board, t);
    if tasks.len() < 2 {
        return None;
    }
    let labels = harness_labels(&env.board, &tasks);
    let i = tasks.iter().position(|x| x.id == t.id)?;
    let others: Vec<String> = tasks
        .iter()
        .enumerate()
        .filter(|(_, x)| x.id != t.id)
        .map(|(j, x)| format!("{} ({})", key_of(&env.board, x), labels[j]))
        .collect();
    let title = format!(
        "Made from the same prompt as {}\n\nClick to compare them.",
        others.join(", ")
    );
    let (app, id) = (env.app.clone(), t.id.clone());
    let color: Hsla = theme::muted().into();
    Some(
        badge(color)
            .id(SharedString::from(format!("fanout-{}", t.id)))
            .min_w_0()
            .cursor_pointer()
            .hover(|s| s.text_color(theme::fg()).underline())
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                app.read(cx).router.open_compare(&id);
            })
            .child(icon("cpu", 11., color))
            .child(
                div()
                    .truncate()
                    .child(huntaway_a11y::text(labels[i].clone())),
            )
            .a11y(Node::new(Role::Button).title(title))
            .into_any_element(),
    )
}
