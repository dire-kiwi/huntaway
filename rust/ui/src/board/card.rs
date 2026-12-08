//! A task's card on the kanban board and its row in the list view (board/TaskCard.tsx), with what they show of it:
//! its key and agent, its type, labels and states (`TaskBadges`, `TaskMarks`), the state at the right of its top line
//! (`CardState`), its attention reason, wait, todos, links and cost, and a plan's or group task's progress.
//!
//! G2.3 hooks in at [`stack_badges`] (the stack, merges-into, set and fan-out badges) and [`merge_work_mark`].

use std::collections::{BTreeSet, HashMap};

use gpui::{
    AnyElement, App, Context, Div, Entity, Hsla, IntoElement, MouseButton, ParentElement, Render,
    SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::Board;
use huntaway_protocol::domain::{
    DocumentLabel, Project, Resolution, ReviewState, Status, TodoStatus,
};
use huntaway_widgets::agent::{Agent, agent_mark};
use huntaway_widgets::links::{BranchIcon, checks_mark, pr_icon};
use huntaway_widgets::status::{Run, run_state, running_dot, status_icon};
use huntaway_widgets::theme::{self, alpha, tw};

use super::TaskBoard;
use crate::app::AppState;
use crate::model::{self, HTask, Progress, ws};
use crate::parts::{Places, icon, star_filled, text};
use huntaway_a11y::{A11yExt as _, Node, Role};

/// What every card is drawn with besides its task.
#[derive(Clone)]
pub struct CardEnv {
    pub board: Board,
    pub now: i64,
    /// The card has room for its badges' words (`Wide`: a content box of 254px or more).
    pub wide: bool,
    pub narrow: bool,
    /// A touch screen (`useTouch`): cards get their move button, as on a phone.
    pub touch: bool,
    /// The task open in the panel.
    pub open: Option<String>,
    pub picked: BTreeSet<String>,
    pub progress: HashMap<String, Progress>,
    pub app: Entity<AppState>,
    pub client: Option<Client>,
    pub view: Entity<TaskBoard>,
    pub places: Places,
}

/// A task being dragged.
#[derive(Clone, Debug)]
pub struct DraggedTask {
    pub id: String,
    pub host: String,
    pub key: String,
    pub title: String,
    pub width: f32,
    /// Dragged out of the Reminders bin: where it's dropped clears its reminder.
    pub from_reminders: bool,
}

/// What a dragged card looks like under the pointer: the card, faded, as the browser's drag image is.
impl Render for DraggedTask {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(self.width))
            .opacity(0.75)
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line_strong())
            .bg(theme::raised())
            .p(px(12.))
            .font_family(theme::SANS)
            .child(
                text(11., 16.5)
                    .mb(px(4.))
                    .font_family(theme::MONO)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(self.key.clone())),
            )
            .child(
                text(13., 17.875)
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(self.title.clone())),
            )
    }
}

fn project_of<'a>(board: &'a Board, t: &HTask) -> Option<&'a Project> {
    let id = t.project_id.as_deref()?;
    board
        .projects
        .iter()
        .find(|p| p.id == id && p.host_id == t.host_id)
        .map(|p| &*p.item)
}

/// The task's key as its card shows it.
pub fn key_of(board: &Board, t: &HTask) -> String {
    format!(
        "{}-{}",
        model::key_prefix(t, project_of(board, t)),
        t.number
    )
}

/// The agent a task runs with: its own config's, else its profile's first, else Claude Code (`taskConfig`).
fn agent_of(board: &Board, t: &HTask) -> Agent {
    let config = |id: &str| {
        board
            .claude_configs
            .iter()
            .find(|c| c.host_id == t.host_id && c.id == id)
    };
    let own = t.claude_config_id.as_deref().and_then(config);
    let own = own.or_else(|| {
        if t.claude_config_id.is_none() && t.session_id.is_some() {
            return None;
        }
        board
            .profiles
            .iter()
            .find(|p| p.host_id == t.host_id && p.id == t.profile_id)
            .and_then(|p| p.claude_config_ids.iter().find_map(|id| config(id)))
    });
    own.and_then(|c| serde_json::to_value(c.agent).ok())
        .and_then(|v| v.as_str().map(Agent::parse))
        .unwrap_or(Agent::Claude)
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

fn label_info(l: DocumentLabel) -> (&'static str, &'static str) {
    match l {
        DocumentLabel::Plan => ("clipboard-list", "plan"),
        DocumentLabel::Artifact => ("sparkles", "artifact"),
        DocumentLabel::Diagram => ("workflow", "diagram"),
    }
}

/// "2/8", and with room "2/8 done" (`ProgressCount`).
fn progress_count(env: &CardEnv, compact: bool, p: Progress) -> Div {
    div()
        .flex()
        .child(huntaway_a11y::text(format!("{}/{}", p.done, p.total)))
        .children(words(env, compact, " done"))
}

/// What kind of task it is and where it stands (`TaskBadges`).
fn task_badges(t: &HTask, env: &CardEnv, compact: bool) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = vec![];
    let progress = env.progress.get(&t.id).copied().filter(|p| p.total > 0);
    let muted = theme::muted();
    if model::is_group_task(t) {
        out.push(
            card_badge(theme::accent())
                .child(icon("folder", 11., theme::accent()))
                .map(|d| match progress {
                    Some(p) if compact => d.child(progress_count(env, compact, p)),
                    Some(p) => d.child(huntaway_a11y::text(format!("{}/{} done", p.done, p.total))),
                    None => d.children(words(env, compact, "group task")),
                })
                .into_any_element(),
        );
    }
    if model::is_scratch(t) {
        out.push(
            card_badge(theme::accent())
                .child(icon("notebook-pen", 12., theme::accent()))
                .children(words(env, compact, "scratch"))
                .into_any_element(),
        );
    }
    for l in model::task_labels(t) {
        let (i, name) = label_info(l);
        let own = progress.filter(|_| l == DocumentLabel::Plan && !model::is_group_task(t));
        out.push(
            card_badge(theme::accent())
                .child(icon(i, 12., theme::accent()))
                .map(|d| match own {
                    Some(p) => d.child(progress_count(env, compact, p)),
                    None => d.children(words(env, compact, name)),
                })
                .into_any_element(),
        );
    }
    let mut state = |i: &str, w: &str| {
        out.push(
            card_badge(muted)
                .child(icon(i, 11., muted))
                .children(words(env, compact, w.to_owned()))
                .into_any_element(),
        );
    };
    if model::merge_queued(t) {
        state("clock", "queued to merge");
    }
    if model::merge_awaits_approval(t) {
        state("shield-question-mark", "merge needs approval");
    }
    if model::rejoins_merge(t) {
        state("git-merge", "rejoins merge queue");
    }
    if model::limit_queued(t) {
        state("hourglass", "usage resets");
    }
    if let Some(Some(f)) = &t.model_fallback {
        out.push(
            card_badge(tw::amber_300())
                .child(icon("shield-alert", 11., tw::amber_300()))
                .child(huntaway_a11y::text(f.to.clone()))
                .into_any_element(),
        );
    }
    out.extend(dependency_badge(t, env, compact));
    out.extend(super::merge_badges::merges_badges(t, env, compact));
    out.extend(stack_badges(t, env, compact));
    out.extend(super::merge_badges::fanout_badge(t, env));
    out.extend(review_badge(t, env, compact));
    out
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
        return Some(
            card_badge(theme::muted())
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
    Some(
        card_badge(theme::faint())
            .child(icon("link-2", 11., theme::faint()))
            .child(huntaway_a11y::text(label))
            .into_any_element(),
    )
}

/// G2.3's badges: a stack level's (board/StackedOn.tsx's `StackedOnBadge`, `LevelsBadge`). What it merges into and
/// what merges into it (`MergesIntoBadge`, `IncomingBadge`), its fan-out (`FanoutBadge`) and set (`SetBadge`) aren't
/// drawn here yet.
pub fn stack_badges(t: &HTask, env: &CardEnv, compact: bool) -> Vec<AnyElement> {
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
            .child(icon(
                if stacked {
                    "layers"
                } else {
                    "arrow-up-from-line"
                },
                11.,
                muted,
            ))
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

/// Its review, while it runs and until its agent works again (task/Review.tsx's `ReviewBadge`).
fn review_badge(t: &HTask, env: &CardEnv, compact: bool) -> Option<AnyElement> {
    let r = t.review.as_ref()?;
    let shows = r.state == ReviewState::Running || (!t.running && t.status != Status::Done);
    if !shows {
        return None;
    }
    let parts = r.reviewers.len().max(1);
    let done = r
        .reviewers
        .iter()
        .filter(|p| p.state != ReviewState::Running)
        .count();
    let (label, tone): (String, Hsla) = match r.state {
        ReviewState::Running => (
            if parts > 1 {
                format!("reviewing {done}/{parts}")
            } else {
                "reviewing".into()
            },
            theme::status(huntaway_widgets::Status::InReview).into(),
        ),
        ReviewState::Passed => ("reviewed".into(), alpha(tw::emerald_400(), 0.9)),
        ReviewState::Issues => (
            format!(
                "{} issue{}",
                r.issues.len(),
                if r.issues.len() == 1 { "" } else { "s" }
            ),
            theme::status(huntaway_widgets::Status::NeedsAttention).into(),
        ),
        ReviewState::Failed => ("review failed".into(), theme::faint().into()),
        ReviewState::Stopped => ("review stopped".into(), theme::faint().into()),
    };
    let mark: AnyElement = match r.state {
        ReviewState::Running => div()
            .size(px(6.))
            .rounded_full()
            .bg(theme::status(huntaway_widgets::Status::InReview))
            .into_any_element(),
        ReviewState::Passed => icon("circle-check", 11., tone).into_any_element(),
        ReviewState::Issues => icon("triangle-alert", 11., tone).into_any_element(),
        _ => icon("circle-slash", 11., tone).into_any_element(),
    };
    let value: Option<AnyElement> = if !compact {
        Some(div().child(huntaway_a11y::text(label)).into_any_element())
    } else if r.state == ReviewState::Issues {
        Some(
            div()
                .flex()
                .child(huntaway_a11y::text(r.issues.len().to_string()))
                .children(words(
                    env,
                    true,
                    if r.issues.len() == 1 {
                        " issue"
                    } else {
                        " issues"
                    },
                ))
                .into_any_element(),
        )
    } else {
        words(env, true, label)
    };
    Some(
        card_badge(tone)
            .child(mark)
            .children(value)
            .into_any_element(),
    )
}

/// Its star and reminder (task/Reminders.tsx's `TaskMarks`).
fn task_marks(t: &HTask, env: &CardEnv, compact: bool) -> Vec<AnyElement> {
    let mut out = vec![];
    if t.starred {
        out.push(
            div()
                .flex()
                .flex_none()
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
            card_badge(color)
                .child(icon(if due { "bell-ring" } else { "bell" }, 11., color))
                .children(words(env, compact, model::reminder_label(at, env.now)))
                .into_any_element(),
        );
    }
    out
}

/// "5m ago", or how long its agent has been at it (`ActivityTime`).
fn activity_time(t: &HTask, now: i64) -> String {
    match (&t.run_started_at, t.running) {
        (Some(since), true) => model::duration(now - model::parse_time(since).unwrap_or(now)),
        _ => model::time_ago(&t.last_activity_at, now),
    }
}

fn resolution_style(r: Resolution) -> (&'static str, Hsla, &'static str) {
    match r {
        Resolution::Done => (
            "circle-check",
            theme::status(huntaway_widgets::Status::Done).into(),
            "Done",
        ),
        Resolution::NotDone => ("circle-slash", alpha(tw::amber_300(), 0.8), "Not done"),
        Resolution::WontFix => ("ban", theme::faint().into(), "Won't fix"),
    }
}

/// The one state at the right of a card's top line, with the time (ui/status.tsx's `CardState`).
fn card_state(t: &HTask, env: &CardEnv) -> impl IntoElement {
    let attention: Hsla = theme::status(huntaway_widgets::Status::NeedsAttention).into();
    let at = |iso: &str| crate::automations::text::locale_string(iso);
    let working = format!(
        "{}{}",
        if model::merge_awaits_approval(t) {
            "Summarizing the merge"
        } else if t.merging {
            "Merging"
        } else {
            "Working"
        },
        t.run_started_at
            .as_deref()
            .map(|s| format!(" since {}", at(s)))
            .unwrap_or_default()
    );
    // React's class for the state's colour, and its tooltip (`CardState`).
    let (mark, color, class, title): (Option<AnyElement>, Hsla, &str, Option<String>) =
        if t.status == Status::NeedsAttention {
            (
                Some(icon("circle-alert", 11., attention).into_any_element()),
                attention,
                "text-st-attention",
                Some(format!(
                    "Needs your input · {}",
                    if t.running {
                        working.to_lowercase()
                    } else {
                        at(&t.last_activity_at)
                    }
                )),
            )
        } else if t.running {
            if let Some(w) = model::agent_waiting(t) {
                (
                    Some(icon("hourglass", 11., theme::muted()).into_any_element()),
                    theme::muted().into(),
                    "text-muted",
                    Some(model::wait_title(w)),
                )
            } else if let Some(w) = model::background_idle(t) {
                (
                    Some(icon("monitor-play", 11., theme::muted()).into_any_element()),
                    theme::muted().into(),
                    "text-muted",
                    Some(model::idle_title(w)),
                )
            } else {
                (
                    Some(running_dot()),
                    theme::status(huntaway_widgets::Status::InProgress).into(),
                    "text-st-progress",
                    Some(working.clone()),
                )
            }
        } else if let (Status::Done, Some(r)) = (t.status, t.resolution) {
            let (i, c, label) = resolution_style(r);
            (
                Some(icon(i, 11., c).into_any_element()),
                c,
                match r {
                    Resolution::Done => "text-st-done",
                    Resolution::NotDone => "text-amber-300/80",
                    Resolution::WontFix => "text-faint",
                },
                Some(format!("Resolution: {label} · {}", at(&t.last_activity_at))),
            )
        } else {
            (None, theme::faint().into(), "", None)
        };
    let mut node = Node::new(Role::Text).attr(
        "class",
        format!("ml-auto flex shrink-0 items-center gap-1 whitespace-nowrap tabular-nums {class}")
            .trim_end()
            .to_string(),
    );
    if let Some(title) = title {
        node = node.title(title);
    }
    let ended = (!t.running && t.status == Status::Done)
        .then_some(t.resolution)
        .flatten();
    div()
        .ml_auto()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .whitespace_nowrap()
        .text_color(color)
        .children(mark)
        .child(
            div()
                .flex()
                .line_height(px(12.))
                .children(
                    ended
                        .filter(|_| env.wide)
                        .map(|r| huntaway_a11y::text(format!("{} · ", resolution_style(r).2))),
                )
                .child(huntaway_a11y::text(activity_time(t, env.now))),
        )
        .a11y(node)
}

/// The height of row `i` of a stack of rows `height` tall and `gap` apart, that keeps each where the web UI has it.
/// GPUI rounds every length to whole pixels before layout (a 16.5px row is 16), so a stack of them drifts from the
/// browser's: the rows alternate between the heights either side, each starting at its offset rounded.
pub fn stacked_row(i: usize, height: f32, gap: f32) -> f32 {
    let top = |i: usize| (i as f32 * (height + gap) + 0.5).floor();
    top(i + 1) - top(i) - gap
}

/// How many of its agent's todos a card lists; the rest are counted.
const CARD_TODOS: usize = 5;

/// The agent's todo list on a card (`CardTodos`).
fn card_todos(t: &HTask) -> Div {
    let todos = &t.todos;
    let more = todos.len().saturating_sub(CARD_TODOS);
    div()
        .mt(px(8.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .text_size(px(12.))
        .line_height(px(16.5))
        .children(todos.iter().take(CARD_TODOS).enumerate().map(|(i, t)| {
            let (mark, color): (&str, Hsla) = match t.status {
                TodoStatus::Completed => ("✓", theme::faint().into()),
                TodoStatus::InProgress => ("◐", theme::fg().into()),
                TodoStatus::Pending => ("○", theme::muted().into()),
            };
            let class = match t.status {
                TodoStatus::Completed => "flex gap-1.5 text-faint line-through",
                TodoStatus::InProgress => "flex gap-1.5 text-fg",
                TodoStatus::Pending => "flex gap-1.5 text-muted",
            };
            div()
                .flex()
                .h(px(stacked_row(i, 16.5, 2.)))
                .gap(px(6.))
                .text_color(color)
                .when(t.status == TodoStatus::Completed, |d| d.line_through())
                .child(div().flex_none().child(huntaway_a11y::text(mark)))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(huntaway_a11y::text(t.text.clone())),
                )
                .a11y(Node::new(Role::ListItem).attr("class", class))
        }))
        .when(more > 0, |d| {
            d.child(
                div()
                    .h(px(stacked_row(CARD_TODOS, 16.5, 2.)))
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(format!(
                        "({more} more item{})",
                        if more == 1 { "" } else { "s" }
                    )))
                    .a11y(Node::new(Role::ListItem).attr("class", "text-faint")),
            )
        })
}

/// What a waiting agent said it waits for (`WaitReason`).
fn wait_reason(t: &HTask) -> Option<String> {
    let w = model::agent_waiting(t)?;
    let pr = w
        .pull_request
        .as_ref()
        .map(|p| format!("watching #{}", p.number));
    match (w.reason.as_deref().filter(|r| !r.is_empty()), pr) {
        (None, None) => None,
        (Some(r), None) => Some(r.to_owned()),
        (None, Some(p)) => Some(p),
        (Some(r), Some(p)) => Some(format!("{r} · {p}")),
    }
}

/// The links row: preview, branch, pull request, checks, external links and cost.
fn links_row(t: &HTask, env: &CardEnv, list: bool) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = vec![];
    if model::shows_preview(t)
        && let Some(url) = &t.preview_url
    {
        out.push(
            super::reads::PreviewDot {
                url: url.clone(),
                host: t.host_id.to_string(),
                label: true,
                client: env.client.clone(),
            }
            .into_any_element(),
        );
    }
    if let Some(branch) = &t.branch {
        let ready = t.worktree_state == huntaway_protocol::domain::WorktreeState::Ready;
        out.push(
            BranchIcon::new(
                branch.clone(),
                if ready {
                    theme::muted()
                } else {
                    theme::faint()
                },
            )
            .into_any_element(),
        );
    }
    if let Some(url) = &t.pr_url {
        out.push(pr_icon(url.clone(), false, theme::muted()).into_any_element());
    }
    if let Some(c) = t.pr_checks.as_ref().filter(|c| {
        t.status != Status::Done
            && c.outcome == huntaway_protocol::domain::PrChecksOutcome::Failed
            && t.pr_url.is_some()
    }) {
        let names: Vec<String> = c.failed.iter().map(|f| f.name.clone()).collect();
        out.push(checks_mark(&c.url, &names, c.more_failed as usize).into_any_element());
    }
    out.extend(merge_work_mark(t, env));
    for l in &t.external_links {
        out.push(
            div()
                .id(SharedString::from(format!("link-{}", l.id)))
                .flex()
                .flex_none()
                .child(huntaway_widgets::agent::asana_mark(11.))
                .into_any_element(),
        );
    }
    if let Some(c) = model::cost(t.cost_usd) {
        out.push(
            div()
                .flex_none()
                .when(!list, |d| d.ml_auto())
                .child(huntaway_a11y::text(c))
                .into_any_element(),
        );
    }
    out
}

/// The card's own interactions: opening it, dragging it, its menu.
fn interactive(
    el: gpui::Stateful<Div>,
    t: &HTask,
    env: &CardEnv,
    key: &str,
    from_reminders: bool,
) -> gpui::Stateful<Div> {
    let (app, view) = (env.app.clone(), env.view.clone());
    let id = t.id.clone();
    let open = {
        let id = id.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            app.update(cx, |a, cx| a.open_task(&id, cx));
        }
    };
    let menu = {
        let (id, view) = (id.clone(), view.clone());
        move |e: &gpui::MouseDownEvent, window: &mut Window, cx: &mut App| {
            // Ctrl + right-click is the lasso's.
            if e.modifiers.control {
                return;
            }
            cx.stop_propagation();
            view.update(cx, |b, cx| b.open_card_menu(&id, e.position, window, cx));
        }
    };
    let places = env.places.clone();
    let drag = DraggedTask {
        id: id.clone(),
        host: t.host_id.to_string(),
        key: key.to_owned(),
        title: t.title.clone(),
        width: 0.,
        from_reminders,
    };
    let pressed = {
        let (id, view) = (id.clone(), view.clone());
        Places::long_press(move |at, window, cx| {
            view.update(cx, |b, cx| b.open_card_menu(&id, at, window, cx));
        })
    };
    el.on_click(open)
        .on_mouse_down(MouseButton::Right, menu)
        // A long press on a touch screen opens the menu as a right click does (its `contextmenu`).
        .child(pressed)
        .on_drag(drag, move |d, _, _, cx| {
            let mut d = d.clone();
            d.width = places
                .get(&format!("card:{}", d.id))
                .map_or(220., |b| f32::from(b.size.width));
            let view = view.clone();
            let id = d.id.clone();
            cx.defer(move |cx| view.update(cx, |b, cx| b.drag_started(&id, cx)));
            cx.new(|_| d)
        })
}

/// A task's card (`TaskCard`).
pub fn task_card(
    t: &HTask,
    env: &CardEnv,
    from_reminders: bool,
    badges: Vec<AnyElement>,
) -> impl IntoElement {
    let key = key_of(&env.board, t);
    let open = env.open.as_deref() == Some(t.id.as_str());
    let picked = env.picked.contains(&t.id);
    let unread = model::unread_in_review(t);
    let review_running = t
        .review
        .as_ref()
        .is_some_and(|r| r.state == ReviewState::Running);
    let border: Hsla = if t.status == Status::NeedsAttention {
        alpha(
            theme::status(huntaway_widgets::Status::NeedsAttention),
            0.35,
        )
    } else if unread {
        alpha(theme::status(huntaway_widgets::Status::InReview), 0.8)
    } else if review_running {
        alpha(theme::status(huntaway_widgets::Status::InReview), 0.4)
    } else {
        theme::line().into()
    };
    let bg: Hsla = if open {
        theme::raised().into()
    } else if unread {
        // `bg-st-review/[0.1]` over the column.
        alpha(theme::status(huntaway_widgets::Status::InReview), 0.1)
    } else {
        theme::panel_2().into()
    };
    let progress = env.progress.get(&t.id).copied().filter(|p| p.total > 0);
    let agent = agent_of(&env.board, t);
    let links = links_row(t, env, false);
    let wont_fix = t.status == Status::Done && t.resolution == Some(Resolution::WontFix);
    let card = div()
        .id(SharedString::from(format!("card-{}", t.id)))
        .flex_none()
        .relative()
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .when(unread, |d| d.bg(theme::panel_2()))
        .p(px(12.))
        .cursor_pointer()
        .hover(|s| s.bg(theme::raised()).border_color(theme::line_strong()))
        .child(env.places.measure(format!("card:{}", t.id)))
        // `bg-st-review/[0.1]` is drawn over the card's own background.
        .when(unread && !open, |d| {
            d.child(div().absolute().inset_0().bg(alpha(
                theme::status(huntaway_widgets::Status::InReview),
                0.1,
            )))
        })
        .child(
            div()
                .relative()
                .flex()
                .items_center()
                .gap(px(8.))
                .mb(px(4.))
                .text_size(px(11.))
                .line_height(px(16.5))
                .text_color(theme::faint())
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.))
                        .font_family(theme::MONO)
                        .when(unread, |d| {
                            d.child(
                                div()
                                    .size(px(8.))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(theme::status(huntaway_widgets::Status::InReview)),
                            )
                        })
                        .child(agent_mark(agent, 11., theme::muted()))
                        .child(huntaway_a11y::text(key.clone())),
                )
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.))
                        .overflow_hidden()
                        .children(task_badges(t, env, true))
                        .children(badges)
                        .children(task_marks(t, env, true)),
                )
                .child(card_state(t, env))
                .when(env.narrow || env.touch, |d| {
                    d.child(move_button(t, env, 10., 8.))
                })
                .a11y(Node::new(Role::Generic)),
        )
        .child(
            text(13., 17.875)
                .relative()
                .text_color(if wont_fix {
                    theme::muted()
                } else {
                    theme::fg()
                })
                .child(huntaway_a11y::text(t.title.clone()))
                .a11y(Node::new(Role::Generic)),
        )
        .when_some(
            t.attention_reason
                .as_ref()
                .filter(|_| t.status == Status::NeedsAttention),
            |d, reason| {
                d.child(
                    div()
                        .mt(px(8.))
                        .rounded(px(6.))
                        .bg(alpha(
                            theme::status(huntaway_widgets::Status::NeedsAttention),
                            0.08,
                        ))
                        .px(px(8.))
                        .py(px(6.))
                        .text_size(px(12.))
                        .line_height(px(16.5))
                        .text_color(alpha(tw::amber_200(), 0.9))
                        .child(
                            div()
                                .line_clamp(3)
                                .child(huntaway_a11y::text(reason.clone())),
                        ),
                )
            },
        )
        .when_some(wait_reason(t), |d, w| {
            d.child(
                div()
                    .mt(px(4.))
                    .line_clamp(2)
                    .text_size(px(12.))
                    .line_height(px(16.5))
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(w)),
            )
        })
        .when(!t.todos.is_empty(), |d| {
            d.child(card_todos(t).a11y(Node::new(Role::List).name("Todo list")))
        })
        .when(!links.is_empty(), |d| {
            d.child(
                div()
                    .mt(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(11.))
                    .line_height(px(16.5))
                    .text_color(theme::faint())
                    .children(links),
            )
        })
        .when_some(progress, |d, p| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(3.))
                    .bg(theme::line())
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(p.done as f32 / p.total as f32))
                            .bg(if p.done == p.total {
                                Hsla::from(theme::status(huntaway_widgets::Status::Done))
                            } else {
                                theme::accent().into()
                            }),
                    ),
            )
        })
        .when(open, |d| d.child(ring(alpha(theme::accent(), 0.6), 1.)))
        .when(picked, |d| d.child(ring(theme::accent().into(), 2.)));
    interactive(card, t, env, &key, from_reminders).a11y(task_node(t, picked))
}

/// A card's, row's or tile's node: `data-task` (and `data-selected`), as `useSelectable` gives the React one.
pub fn task_node(t: &HTask, picked: bool) -> Node {
    let node = Node::new(Role::Generic)
        .key(format!("task:{}", t.id))
        .attr("data-task", t.id.clone());
    if picked {
        node.attr("data-selected", "true")
    } else {
        node
    }
}

/// A ring drawn inside a card's edge (`ring-1`, and `[data-selected]`'s outline).
fn ring(color: Hsla, width: f32) -> Div {
    div()
        .absolute()
        .inset_0()
        .rounded(px(7.))
        .border(px(width))
        .border_color(color)
}

/// The button that moves a card on a phone or a touch screen (`MoveButton`), `h-8 w-8` with `-my-<my> -mr-<mr>`.
fn move_button(t: &HTask, env: &CardEnv, my: f32, mr: f32) -> impl IntoElement {
    let (view, id) = (env.view.clone(), t.id.clone());
    let (places, place) = (env.places.clone(), format!("move:{}", t.id));
    div()
        .id(SharedString::from(format!("move-{}", t.id)))
        .relative()
        .child(places.measure(place.clone()))
        .child(huntaway_a11y::open(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                .name(format!("Move {} to…", t.title))
                .title("Move to…")
                .attr("aria-haspopup", "menu"),
        ))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(32.))
        .my(px(-my))
        .mr(px(-mr))
        .rounded(px(6.))
        .hover(|s| s.bg(theme::white(0.05)))
        .child(icon("ellipsis", 16., theme::faint()))
        .on_click(move |e, window, cx| {
            cx.stop_propagation();
            // Under the button, from its right edge (`onMenu`).
            let at = places.get(&place).map_or(e.position(), |b| {
                gpui::point(b.right(), b.bottom() + px(4.))
            });
            view.update(cx, |b, cx| b.open_card_menu(&id, at, window, cx));
        })
}

/// A task's row in the list view (`TaskRow`).
pub fn task_row(t: &HTask, env: &CardEnv, window: &Window) -> impl IntoElement {
    let key = key_of(&env.board, t);
    let open = env.open.as_deref() == Some(t.id.as_str());
    let unread = model::unread_in_review(t);
    let picked = env.picked.contains(&t.id);
    let agent = agent_of(&env.board, t);
    let resolution = (t.status == Status::Done).then_some(t.resolution).flatten();
    let run = t.running.then(|| {
        if model::background_idle(t).is_some() {
            Run::Idle
        } else if model::agent_waiting(t).is_some() {
            Run::Waiting
        } else if model::merge_awaits_approval(t) {
            Run::Summarizing
        } else if t.merging {
            Run::Merging
        } else {
            Run::Working
        }
    });
    let narrow = env.narrow;
    let status_el = div()
        .relative()
        .pt(px(2.))
        .child(status_icon(ws(t.status), 14))
        .when(unread, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(-2.))
                    .right(px(-4.))
                    .size(px(8.))
                    .rounded_full()
                    .bg(theme::status(huntaway_widgets::Status::InReview)),
            )
        });
    let key_el = div()
        .when(!narrow, |d| d.w(px(56.)))
        .flex_none()
        .pt(px(1.))
        .font_family(theme::MONO)
        .text_size(px(11.5))
        .line_height(px(17.25))
        .text_color(theme::faint())
        .child(huntaway_a11y::text(key.clone()));
    // On a phone the title is on a line of its own under the rest (`narrow:order-last narrow:basis-full`), in two
    // lines at most.
    let title_el = div()
        .flex_1()
        .min_w_0()
        .when(narrow, |d| d.w_full().pl(px(22.)))
        .child(
            div()
                .map(|d| {
                    if narrow {
                        d.line_clamp(2)
                    } else {
                        d.truncate()
                    }
                })
                .text_size(px(13.))
                .line_height(px(19.5))
                .text_color(theme::fg())
                .child(huntaway_a11y::text(t.title.clone())),
        )
        .when_some(
            t.attention_reason
                .as_ref()
                .filter(|_| t.status == Status::NeedsAttention),
            |d, r| {
                d.child(
                    div()
                        .mt(px(2.))
                        .line_clamp(2)
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(alpha(tw::amber_200(), 0.8))
                        .child(huntaway_a11y::text(r.clone())),
                )
            },
        )
        .when_some(wait_reason(t), |d, w| {
            d.child(
                div()
                    .mt(px(2.))
                    .truncate()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(w)),
            )
        });
    let meta_el = div()
        .flex()
        .items_center()
        .map(|d| {
            if narrow {
                d.flex_1().min_w_0().gap(px(8.)).overflow_hidden()
            } else {
                d.flex_none().gap(px(12.))
            }
        })
        .pt(px(1.))
        .text_size(px(11.5))
        .line_height(px(17.25))
        .text_color(theme::faint())
        .children(task_marks(t, env, false))
        .children(task_badges(t, env, false))
        .children(run.map(|r| run_state(window, r, 11.5)))
        .children(resolution.map(|r| {
            let (i, c, label) = resolution_style(r);
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .text_color(c)
                .child(icon(i, 11., c))
                .child(huntaway_a11y::text(label))
        }))
        .children(links_row(t, env, true))
        .child(agent_mark(agent, 12., theme::muted()))
        .child(
            div()
                .map(|d| {
                    if narrow {
                        d.ml_auto().flex_none()
                    } else {
                        d.w(px(56.))
                    }
                })
                .flex()
                .justify_end()
                .child(huntaway_a11y::text(activity_time(t, env.now))),
        );
    let row = div()
        .id(SharedString::from(format!("row-{}", t.id)))
        .relative()
        .flex_1()
        .cursor_pointer()
        .bg(if open {
            Hsla::from(theme::raised())
        } else if unread {
            alpha(theme::status(huntaway_widgets::Status::InReview), 0.1)
        } else {
            alpha(theme::panel(), 0.6)
        })
        .hover(|s| s.bg(theme::raised()))
        .child(env.places.measure(format!("card:{}", t.id)))
        .map(|d| {
            if narrow {
                // `narrow:flex-wrap narrow:gap-x-2 narrow:px-3`: the icon, key, marks and time, then the title.
                d.flex()
                    .flex_col()
                    .gap(px(12.))
                    .px(px(12.))
                    .py(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(status_el)
                            .child(key_el)
                            .child(meta_el)
                            .child(move_button(t, env, 6., 6.)),
                    )
                    .child(title_el)
            } else {
                d.flex()
                    .items_start()
                    .gap(px(12.))
                    .px(px(16.))
                    .py(px(10.))
                    .child(status_el)
                    .child(key_el)
                    .child(title_el)
                    .child(meta_el)
                    .when(env.touch, |d| d.child(move_button(t, env, 6., 6.)))
            }
        })
        .when(open, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.))
                    .bg(theme::accent()),
            )
        })
        .when(picked, |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .border_2()
                    .border_color(theme::accent()),
            )
        });
    interactive(row, t, env, &key, false).a11y(task_node(t, picked))
}

/// A pen's label over a card whose task is in a pen (Pens.tsx's `CardPenLabel`): G2.3's. None yet.
pub fn pen_label(_t: &HTask, _env: &CardEnv) -> Option<AnyElement> {
    None
}
