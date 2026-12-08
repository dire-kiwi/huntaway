//! The badges and marks of a task's card and list row (TaskCard.tsx's `TaskBadges`, task/Reminders.tsx's `TaskMarks`,
//! ui/AgentIcon.tsx): its type and labels, what its merge and its agent wait for, what it depends on and lands with, its
//! set, its review, its star and reminder, each with React's title.

use gpui::{
    AnyElement, Div, Hsla, IntoElement, ParentElement, SharedString, Stateful, Styled, div,
    prelude::*, px,
};
use huntaway_a11y::{Node, Role};
use huntaway_client::board::Board;
use huntaway_protocol::domain::thread_permission::model_name;
use huntaway_protocol::domain::{
    DocumentLabel, ModelFallbackReason, Resolution, ReviewState, Status,
};
use huntaway_widgets::agent::Agent;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{focus, tooltip};

use super::card::{CardEnv, project_of};
use crate::automations::text::{locale_string, reset_time};
use crate::model::{self, HTask, Progress};
use crate::parts::{icon, star_filled};
use crate::review::model::{Tone, describe_review, review_parts};

/// The mark of the agent the task runs with, titled with its model and config (`AgentIcon`). Its model is its own, or
/// else the one its latest reply came from.
pub fn agent_icon(t: &HTask, env: &CardEnv, size: f32) -> impl IntoElement {
    let config = crate::task::model::task_config(&env.board, &t.host_id, t);
    let agent = match config.map(|c| c.agent) {
        Some(huntaway_protocol::domain::Agent::Codex) => Agent::Codex,
        Some(huntaway_protocol::domain::Agent::Acp) => Agent::Acp,
        _ => Agent::Claude,
    };
    let model = t
        .model
        .clone()
        .filter(|m| !m.is_empty())
        .or_else(|| t.context.as_ref().and_then(|c| c.model.clone()))
        .unwrap_or_else(|| "default model".into());
    let config = config.map_or("Claude's default config".to_string(), |c| {
        format!("{} config", c.name)
    });
    let title = format!("{} · {model} · {config}", agent.label());
    huntaway_widgets::agent::agent_icon(agent, &model, size)
        .child(huntaway_a11y::open(
            Node::new(Role::Image)
                .name(format!("{}: {model}", agent.label()))
                .title(title.clone()),
        ))
        .tooltip(tooltip::text(title))
}

/// A badge on a card's top line: an icon and a short value (`CARD_BADGE`).
fn card_badge(color: impl Into<Hsla>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .whitespace_nowrap()
        .text_color(color)
}

/// Words that only show once the card has room (`Wide`), or always in a list row.
fn words(env: &CardEnv, compact: bool, w: impl Into<SharedString>) -> Option<AnyElement> {
    (!compact || env.wide).then(|| div().child(huntaway_a11y::text(w)).into_any_element())
}

/// A label's id, icon, name and hint (`LABEL_INFO`).
fn label_info(l: DocumentLabel) -> (&'static str, &'static str, &'static str, &'static str) {
    match l {
        DocumentLabel::Plan => (
            "plan",
            "clipboard-list",
            "Plan",
            "A plan its agent publishes with docs, and you iterate on together",
        ),
        DocumentLabel::Artifact => (
            "artifact",
            "sparkles",
            "Artifact",
            "A designed page published with docs: a document, explainer, dashboard or prototype",
        ),
        DocumentLabel::Diagram => (
            "diagram",
            "workflow",
            "Diagram",
            "A diagram published with docs",
        ),
    }
}

/// "2/8", and with room "2/8 done" (`ProgressCount`).
fn progress_count(env: &CardEnv, compact: bool, p: Progress) -> Div {
    div()
        .flex()
        .child(huntaway_a11y::text(format!("{}/{}", p.done, p.total)))
        .children(words(env, compact, " done"))
}

/// A badge that says what it is when hovered.
fn titled(id: &'static str, color: impl Into<Hsla>, title: String) -> Stateful<Div> {
    card_badge(color)
        .id(id)
        .child(huntaway_a11y::open(
            Node::new(Role::Text).title(title.clone()),
        ))
        .tooltip(tooltip::text(title))
}

/// What a scratch task, or a task's label, is (`taskTypeInfo`'s hints).
const SCRATCH_HINT: &str = "Its agent works in its own folder, with no worktree, on whatever you ask: in a project it reads the repository, in no project it has none";

/// A scratch task's badge, or a label's: a plan's with how the tasks it created are doing (`TaskTypeBadge`).
fn type_badge(
    (id, i, label, hint): (&'static str, &str, &str, &str),
    progress: Option<Progress>,
    env: &CardEnv,
    compact: bool,
) -> AnyElement {
    let title = match progress {
        Some(p) => format!(
            "{label}: {} of the {} tasks it created are done",
            p.done, p.total
        ),
        None if compact => format!("{label}: {hint}"),
        None => hint.to_string(),
    };
    titled(id, theme::accent(), title)
        .child(icon(i, 12., theme::accent()))
        .map(|d| match progress {
            Some(p) => d.child(progress_count(env, compact, p)),
            None => d.children(words(env, compact, label.to_lowercase())),
        })
        .into_any_element()
}

/// What kind of task it is and where it stands (`TaskBadges`).
pub fn task_badges(t: &HTask, env: &CardEnv, compact: bool) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = vec![];
    let progress = env.progress.get(&t.id).copied().filter(|p| p.total > 0);
    let muted = theme::muted();
    if model::is_group_task(t) {
        let mut title =
            "Group task: plans the work of the group's projects and creates their tasks"
                .to_string();
        if compact && let Some(p) = progress {
            title += &format!(" ({} of {} done)", p.done, p.total);
        }
        out.push(
            titled("group-task", theme::accent(), title)
                .child(icon("folder", 11., theme::accent()))
                .map(|d| match progress {
                    Some(p) => d.child(progress_count(env, compact, p)),
                    None => d.children(words(env, compact, "group task")),
                })
                .into_any_element(),
        );
    }
    if model::is_scratch(t) {
        let info = ("scratch", "notebook-pen", "Scratch", SCRATCH_HINT);
        out.push(type_badge(info, None, env, compact));
    }
    for l in model::task_labels(t) {
        let own = progress.filter(|_| l == DocumentLabel::Plan && !model::is_group_task(t));
        out.push(type_badge(label_info(l), own, env, compact));
    }
    let mut state = |id: &'static str, i: &str, w: &str, title: String| {
        out.push(
            titled(id, muted, title)
                .child(icon(i, 11., muted))
                .children(words(env, compact, w.to_owned()))
                .into_any_element(),
        );
    };
    // A stack level waits for the one below it instead (its own badge says so), and a set's task for the rest of it.
    let set_wait = crate::task::set_wait(t, &t.host_id, &env.board);
    if let Some(why) = &set_wait {
        state("set-wait", "boxes", "waits for its set", why.clone());
    }
    if model::merge_queued(t)
        && set_wait.is_none()
        && crate::stacks::stack_wait(t, &env.board).is_none()
    {
        state(
            "queued",
            "clock",
            "queued to merge",
            "Queued to merge: waits for the merge in progress in this project".into(),
        );
    }
    if model::merge_awaits_approval(t) {
        state(
            "approval",
            "shield-question-mark",
            "merge needs approval",
            "The merge waits for your approval: its agent summarizes what will be merged, then you approve or deny it in its thread".into(),
        );
    }
    if model::rejoins_merge(t) {
        state(
            "rejoins",
            "git-merge",
            "rejoins merge queue",
            "Stepped out of the merge queue to make changes: rejoins it when its agent is done"
                .into(),
        );
    }
    // Waiting for its config's usage limit to reset, and how long that is from now (`LimitBadge`).
    if let Some(at) = t
        .limit_reset_at
        .as_deref()
        .filter(|_| model::limit_queued(t))
    {
        let title = format!(
            "Waiting for its config's usage limit to reset ({}); its agent carries on then",
            reset_time(at)
        );
        out.push(
            titled("limit", muted, title)
                .child(icon("hourglass", 11., muted))
                .children(words(env, compact, "usage resets"))
                .child(huntaway_a11y::text(crate::analytics::usage::resets_in(
                    at, env.now,
                )))
                .into_any_element(),
        );
    }
    if let Some(Some(f)) = &t.model_fallback {
        let (from, to) = (model_name(&f.from), model_name(&f.to));
        let why = if f.reason == ModelFallbackReason::Refusal {
            format!("{from}'s safeguards flagged this session")
        } else {
            format!("{from} failed")
        };
        let title = format!(
            "{why} ({}), so {to} answers it instead of {from}.",
            locale_string(&f.at)
        );
        out.push(
            titled("fallback", tw::amber_300(), title)
                .child(icon("shield-alert", 11., tw::amber_300()))
                .child(huntaway_a11y::text(to))
                .into_any_element(),
        );
    }
    out.extend(dependency_badge(t, env, compact));
    out.extend(super::merge_badges::merges_badges(t, env, compact));
    out.extend(stack_badges(t, env, compact));
    out.extend(super::merge_badges::fanout_badge(t, env));
    out.extend(set_badge(t, env, compact));
    out.extend(review_badge(t, env, compact));
    out
}

/// Its place in its set and the set's size ("1 of 3"), the lead's with a crown (`SetBadge`).
fn set_badge(t: &HTask, env: &CardEnv, compact: bool) -> Option<AnyElement> {
    let set = crate::sets::set_of(env.board.tasks.values(), t);
    if set.len() < 2 {
        return None;
    }
    let leads = |t: &HTask| t.lead_id.clone().flatten().is_none();
    let lead = leads(t);
    let place = set.iter().position(|x| x.id == t.id).map_or(0, |i| i + 1);
    let place = format!("{place} of {}", set.len());
    let names: Vec<String> = set
        .iter()
        .map(|x| {
            let project = project_of(&env.board, x)
                .map(|p| format!(" ({})", p.name))
                .unwrap_or_default();
            let key = super::card::key_of(&env.board, x);
            format!("{key}{project}{}", if leads(x) { ", the lead" } else { "" })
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
    let color = if lead {
        theme::accent()
    } else {
        theme::muted()
    };
    Some(
        card_badge(color)
            .id("set")
            .child(huntaway_a11y::open(
                Node::new(Role::Text)
                    .title(title.clone())
                    .attr("data-set", place.clone()),
            ))
            .tooltip(tooltip::text(title))
            .child(icon(if lead { "crown" } else { "layers" }, 11., color))
            .child(huntaway_a11y::text(place))
            .when(lead, |d| d.children(words(env, compact, "lead")))
            .into_any_element(),
    )
}

/// Queued for its dependencies, or which ones it still waits on (board/Dependencies.tsx's `DependencyBadge`).
fn dependency_badge(t: &HTask, env: &CardEnv, compact: bool) -> Option<AnyElement> {
    let project = project_of(&env.board, t);
    let prefix = project.map_or("T", |p| p.key.as_str());
    let merged =
        |d: &HTask| d.status == Status::Done && d.resolution.is_none_or(|r| r == Resolution::Done);
    let unmet: Vec<&HTask> = t
        .depends_on
        .iter()
        .filter_map(|id| env.board.tasks.get(id))
        .filter(|d| !merged(d))
        .collect();
    let queued =
        t.waiting && t.status == Status::InProgress && !t.running && t.limit_reset_at.is_none();
    if queued {
        let keys: Vec<String> = unmet
            .iter()
            .map(|d| format!("{prefix}-{}", d.number))
            .collect();
        let title = format!(
            "Queued: its agent starts once {} {} merged",
            if keys.is_empty() {
                "the tasks it depends on".to_string()
            } else {
                keys.join(", ")
            },
            if unmet.len() == 1 { "is" } else { "are" }
        );
        return Some(
            titled("dependencies", theme::muted(), title)
                .child(icon("clock", 11., theme::muted()))
                .children(words(env, compact, "queued"))
                .into_any_element(),
        );
    }
    if unmet.is_empty() || t.status == Status::Done {
        return None;
    }
    let label = match (unmet.as_slice(), compact) {
        ([only], false) => format!("{prefix}-{}", only.number),
        (_, false) => format!("{} deps", unmet.len()),
        ([only], true) if env.wide => format!("{prefix}-{}", only.number),
        ([only], true) => only.number.to_string(),
        (_, true) if env.wide => format!("{} deps", unmet.len()),
        (_, true) => unmet.len().to_string(),
    };
    let names: Vec<String> = unmet
        .iter()
        .map(|d| format!("{prefix}-{} ({})", d.number, d.title))
        .collect();
    let title = format!("Depends on {} being merged", names.join(", "));
    Some(
        titled("dependencies", theme::faint(), title)
            .child(icon("link-2", 11., theme::faint()))
            .child(huntaway_a11y::text(label))
            .into_any_element(),
    )
}

/// A stack level's badges (board/StackedOn.tsx's `StackedOnBadge`, `LevelsBadge`).
fn stack_badges(t: &HTask, env: &CardEnv, compact: bool) -> Vec<AnyElement> {
    stacked_on_badge(t, env, compact)
        .into_iter()
        .chain(levels_badge(t, env, compact))
        .collect()
}

/// A task's key as a stack badge names it: its project's prefix and number.
fn short_key(board: &Board, t: &HTask) -> (String, i64) {
    let prefix = project_of(board, t).map_or_else(|| "T".to_string(), |p| p.key.clone());
    (prefix, t.number)
}

/// Its status as a stack badge says it: "merged", "closed", else its column's name (`statusLabel`).
fn stack_status_label(t: &HTask) -> &'static str {
    if crate::stacks::is_merged(t) {
        "merged"
    } else if t.status == Status::Done {
        "closed"
    } else {
        model::status_label(t.status)
    }
}

/// On a stack level's card: the task it lands after ("after SHOP-1", "stacked on SHOP-1" on GitHub), and once it's in
/// Ready for merge that it waits for it; that it's being restacked, or couldn't be; or that the one below was closed or
/// deleted (`StackedOnBadge`). Opens the task below.
fn stacked_on_badge(t: &HTask, env: &CardEnv, compact: bool) -> Option<AnyElement> {
    use huntaway_protocol::domain::TaskRestack;
    let below_id = crate::stacks::stacked_below_id(t);
    let below = below_id.and_then(|id| env.board.tasks.get(id));
    let open = t.status != Status::Done;
    #[derive(PartialEq)]
    enum St {
        Restack,
        Conflict,
        Deleted,
        Merged,
        Closed,
        Open,
    }
    let st = if open && t.restack == Some(TaskRestack::Due) {
        St::Restack
    } else if open && t.restack == Some(TaskRestack::Conflict) {
        St::Conflict
    } else if below_id.is_none() {
        return None;
    } else if let Some(b) = below {
        if crate::stacks::is_merged(b) {
            St::Merged
        } else if b.status == Status::Done {
            St::Closed
        } else {
            St::Open
        }
    } else {
        St::Deleted
    };
    if st == St::Merged || !open {
        return None;
    }
    let github = t.github_stack.is_some();
    let key = below.map(|b| {
        let (p, n) = short_key(&env.board, b);
        format!("{p}-{n}")
    });
    let short = below.map(|b| {
        let (p, n) = short_key(&env.board, b);
        if compact && !env.wide {
            n.to_string()
        } else {
            format!("{p}-{n}")
        }
    });
    let held = matches!(st, St::Closed | St::Deleted);
    let waits = st == St::Open && t.status == Status::ReadyForMerge;
    let short = short.unwrap_or_default();
    let label = match st {
        St::Restack => "restacking".to_string(),
        St::Conflict => "restack conflict".to_string(),
        St::Deleted => "below deleted".to_string(),
        St::Closed => format!("{short} closed"),
        _ if waits => format!("waits for {short}"),
        _ if github => format!("stacked on {short}"),
        _ => format!("after {short}"),
    };
    let by = if github { "GitHub" } else { "the board" };
    let below_title = below.map(|b| b.title.clone()).unwrap_or_default();
    let k = key.clone().unwrap_or_else(|| "The task below".into());
    let title = match st {
        St::Restack => format!("{k} is merged: {by} is restacking this onto where it went"),
        St::Conflict => format!("{k} is merged, but the board couldn't restack this onto where it went: its agent is asked to"),
        St::Deleted => "The task this landed after was deleted: its merge waits until you choose where it goes now (in its sidebar)".into(),
        St::Closed => format!("{k} ({below_title}), which this lands after, was closed without being merged: its merge waits until you choose where it goes now (in its sidebar)"),
        _ if github => format!(
            "Stacked on {k} ({below_title}) on GitHub: its pull request is in a GitHub stack with {k}'s, and it merges after it{}. Once {k} is merged, GitHub restacks it.",
            if waits { ", which it waits for" } else { "" }
        ),
        _ => format!(
            "Lands after {k} ({below_title}): its pull request targets that branch, and it merges after {k}{}. It's an ordinary pull request, not in a stack on GitHub: the board restacks it once {k} is merged.",
            if waits { ", which it waits for" } else { "" }
        ),
    };
    let color: Hsla = if held || st == St::Conflict {
        theme::status(huntaway_widgets::Status::NeedsAttention).into()
    } else {
        theme::muted().into()
    };
    let (app, below) = (env.app.clone(), below.map(|b| b.id.clone()));
    Some(
        card_badge(color)
            .id(SharedString::from(format!("stacked-on-{}", t.id)))
            .child(huntaway_a11y::open(
                Node::new(Role::Button).title(title.clone()),
            ))
            .tooltip(huntaway_widgets::tooltip::text(title))
            .cursor_pointer()
            .child(icon(
                if github {
                    "layers"
                } else {
                    "arrow-up-from-line"
                },
                11.,
                color,
            ))
            .child(huntaway_a11y::text(label))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                if let Some(id) = &below {
                    app.update(cx, |a, cx| a.open_task(id, cx));
                }
            })
            .into_any_element(),
    )
}

/// On the card of a task others land after: how many ("1 after", "2 stacked" when all are on GitHub), each with where
/// it stands in its title (`LevelsBadge`).
fn levels_badge(t: &HTask, env: &CardEnv, compact: bool) -> Option<AnyElement> {
    if t.status == Status::Done {
        return None;
    }
    let mut levels: Vec<&HTask> = env
        .board
        .tasks
        .values()
        .filter(|x| {
            x.host_id == t.host_id
                && crate::stacks::stacked_below_id(x) == Some(t.id.as_str())
                && x.status != Status::Done
        })
        .collect();
    if levels.is_empty() {
        return None;
    }
    levels.sort_by_key(|x| x.number);
    let stacked = levels.iter().all(|x| x.github_stack.is_some());
    let title = format!(
        "Landing after this task:\n{}",
        levels
            .iter()
            .map(|x| {
                let (p, n) = short_key(&env.board, x);
                format!(
                    "{p}-{n} {} ({}{})",
                    x.title,
                    stack_status_label(x),
                    if x.github_stack.is_some() {
                        ", stacked on it on GitHub"
                    } else {
                        ""
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    );
    let word = if stacked { " stacked" } else { " after" };
    let muted = theme::muted();
    Some(
        card_badge(muted)
            .id(SharedString::from(format!("levels-{}", t.id)))
            .child(huntaway_a11y::open(
                Node::new(Role::Text).title(title.clone()),
            ))
            .tooltip(huntaway_widgets::tooltip::text(title))
            .child(
                icon(
                    if stacked {
                        "layers"
                    } else {
                        "arrow-up-from-line"
                    },
                    11.,
                    muted,
                )
                // `rotate-180`
                .with_transformation(gpui::Transformation::rotate(gpui::percentage(0.5))),
            )
            .child(huntaway_a11y::text(levels.len().to_string()))
            .children(words(env, compact, word))
            .into_any_element(),
    )
}

/// What a task in review has to merge (board/MergeWork.tsx's `MergeWorkMark`), read of its host.
pub fn merge_work_mark(t: &HTask, env: &CardEnv) -> Option<AnyElement> {
    super::reads::marks_merge_work(t).then(|| {
        super::reads::MergeWorkMark {
            task: t.clone(),
            client: env.client.clone(),
            line: false,
        }
        .into_any_element()
    })
}

/// Its review, while it runs and until its agent works again (task/Review.tsx's `ReviewBadge`); opens the thread of the
/// first reviewer that found issues, else of one still at it.
fn review_badge(t: &HTask, env: &CardEnv, compact: bool) -> Option<AnyElement> {
    let r = t.review.as_ref()?;
    let shows = r.state == ReviewState::Running || (!t.running && t.status != Status::Done);
    if !shows {
        return None;
    }
    let parts = review_parts(r);
    let threads: Vec<_> = parts
        .iter()
        .map(|p| env.board.tasks.get(&p.thread_id).map(|t| &*t.item))
        .collect();
    let d = describe_review(r, &threads);
    let tone: Hsla = match d.tone {
        Tone::Running => theme::status(huntaway_widgets::Status::InReview).into(),
        Tone::Ok => alpha(tw::emerald_400(), 0.9),
        Tone::Warn => theme::status(huntaway_widgets::Status::NeedsAttention).into(),
        Tone::Muted => theme::faint().into(),
    };
    let mark: AnyElement = match d.tone {
        Tone::Running => div()
            .size(px(6.))
            .rounded_full()
            .bg(tone)
            .into_any_element(),
        Tone::Ok => icon("circle-check", 11., tone).into_any_element(),
        Tone::Warn => icon("triangle-alert", 11., tone).into_any_element(),
        Tone::Muted => icon("circle-slash", 11., tone).into_any_element(),
    };
    let value: Option<AnyElement> = if compact && r.state == ReviewState::Issues {
        let n = r.issues.len();
        Some(
            div()
                .flex()
                .child(huntaway_a11y::text(n.to_string()))
                .children(words(env, true, if n == 1 { " issue" } else { " issues" }))
                .into_any_element(),
        )
    } else {
        words(env, compact, d.label.clone())
    };
    let label = if compact {
        format!("Review: {}\n", d.label)
    } else {
        String::new()
    };
    let title = format!("{label}{}\n\nClick to open the review thread.", d.title);
    let with = |state| parts.iter().find(|p| p.state == state);
    let thread = with(ReviewState::Issues)
        .or_else(|| with(ReviewState::Running))
        .or(parts.first())
        .map_or_else(|| r.thread_id.clone(), |p| p.thread_id.clone());
    let app = env.app.clone();
    Some(
        card_badge(tone)
            .id("review")
            .child(huntaway_a11y::open(
                Node::new(Role::Button).title(title.clone()),
            ))
            .tooltip(tooltip::text(title))
            .cursor_pointer()
            .hover(|s| s.underline())
            .map(focus::button)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                app.update(cx, |a, cx| a.open_task(&thread, cx));
            })
            .child(mark)
            .children(value)
            .into_any_element(),
    )
}

/// Its star and reminder (task/Reminders.tsx's `TaskMarks`).
pub fn task_marks(t: &HTask, env: &CardEnv, compact: bool) -> Vec<AnyElement> {
    let mut out = vec![];
    if t.starred {
        out.push(
            titled("starred", tw::amber_300(), "Starred".into())
                .child(star_filled(11., tw::amber_300()))
                .into_any_element(),
        );
    }
    if let Some(at) = &t.remind_at {
        let due = model::is_due(t, env.now);
        let color: Hsla = if due {
            tw::amber_300().into()
        } else {
            theme::muted().into()
        };
        out.push(
            titled("reminder", color, reminder_title(t, at, env.now))
                .child(icon(if due { "bell-ring" } else { "bell" }, 11., color))
                .children(words(env, compact, model::reminder_label(at, env.now)))
                .into_any_element(),
        );
    }
    out
}

/// "Reminder: in 2 hours, 12/1/2026, 3:26:00 AM · what for".
pub fn reminder_title(t: &HTask, at: &str, now: i64) -> String {
    let what = t
        .reminder
        .as_deref()
        .filter(|r| !r.is_empty())
        .map(|r| format!(" · {r}"))
        .unwrap_or_default();
    format!(
        "Reminder: {}, {}{what}",
        model::reminder_label(at, now),
        locale_string(at)
    )
}
