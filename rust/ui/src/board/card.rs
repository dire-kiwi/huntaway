//! A task's card on the kanban board and its row in the list view (board/TaskCard.tsx), with what they show of it:
//! its key and agent, its badges and marks ([`super::badges`]), the state at the right of its top line
//! (`CardState`), its attention reason, wait, todos, links and cost, and a plan's or group task's progress.

use std::collections::{BTreeSet, HashMap};

use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Hsla, IntoElement, MouseButton,
    ParentElement, Render, SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::Board;
use huntaway_protocol::domain::{Project, Resolution, ReviewState, Status, TodoStatus};
use huntaway_widgets::focus;
use huntaway_widgets::links::{BranchIcon, checks_mark, pr_icon};
use huntaway_widgets::status::{Run, run_state, running_dot, status_icon};
use huntaway_widgets::theme::{self, alpha, tw};

use super::{TaskBoard, badges};
use crate::app::AppState;
use crate::model::{self, HTask, Progress, ws};
use crate::parts::{Places, icon, text};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_widgets::tooltip::Titled as _;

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

pub(super) fn project_of<'a>(board: &'a Board, t: &HTask) -> Option<&'a Project> {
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

/// What a waiting agent said it waits for, and the pull request it watches, linked (`WaitReason`): on up to two lines, or
/// on one in the list (`line`).
fn wait_reason(t: &HTask, leading: f32, line: bool) -> Option<AnyElement> {
    let w = model::agent_waiting(t)?;
    let reason = w.reason.as_deref().filter(|r| !r.is_empty());
    let pr = w.pull_request.as_ref();
    if reason.is_none() && pr.is_none() {
        return None;
    }
    let el = div()
        .text_size(px(12.))
        .line_height(px(leading))
        .text_color(theme::muted());
    let title = model::wait_title(w);
    let node = Node::new(Role::Generic);
    let Some(pr) = pr else {
        return reason.map(|r| {
            el.id("wait-reason")
                .map(|d| if line { d.truncate() } else { d.line_clamp(2) })
                .child(huntaway_a11y::text(r.to_owned()))
                .titled(node, title)
                .into_any_element()
        });
    };
    let link = huntaway_widgets::links::link("watching", pr.url.clone().into())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(3.5))
        .hover(|s| s.text_color(theme::fg()))
        .child(huntaway_widgets::icon(
            huntaway_widgets::Icon::GitPullRequest,
            11.,
            theme::muted(),
        ))
        .child(huntaway_a11y::text(format!("watching #{}", pr.number)));
    Some(
        el.id("wait-reason")
            .flex()
            .min_w_0()
            .overflow_hidden()
            .when(!line, |d| d.flex_wrap().max_h(px(2. * leading)))
            .when_some(reason, |d, r| {
                d.child(
                    div()
                        .min_w_0()
                        .when(line, |d| d.truncate())
                        .child(huntaway_a11y::text(r.to_owned())),
                )
                .child(huntaway_a11y::text("\u{a0}\u{b7}\u{a0}"))
            })
            .child(link)
            .titled(node, title)
            .into_any_element(),
    )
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
    out.extend(badges::merge_work_mark(t, env));
    for l in &t.external_links {
        // An icon that opens the Asana task (`ExternalLinkIcon`).
        let name = if l.title.is_empty() { &l.url } else { &l.title };
        let title = format!("Asana: {name}");
        let id = SharedString::from(format!("link-{}", l.id));
        out.push(
            huntaway_widgets::links::titled_link(id, l.url.clone().into(), title.into())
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
    focus: &FocusHandle,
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
    // A button to the keyboard too: Tab stops at it, and Enter or Space opens it (`opensTask`).
    el.track_focus(focus)
        .on_click(open)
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
pub fn task_card(t: &HTask, env: &CardEnv, from_reminders: bool) -> impl IntoElement {
    let (t, env) = (t.clone(), env.clone());
    let id = SharedString::from(format!("card-focus-{}", t.id));
    focus::stop(id, move |focus, window, _| {
        card(&t, &env, from_reminders, &focus, window).into_any_element()
    })
}

fn card(
    t: &HTask,
    env: &CardEnv,
    from_reminders: bool,
    focus: &FocusHandle,
    window: &Window,
) -> impl IntoElement {
    let ringed = focus::visible(focus, window);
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
                        .when(unread, |d| d.child(new_in_review()))
                        .child(badges::agent_icon(t, env, 11.))
                        .child(huntaway_a11y::text(key.clone())),
                )
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.))
                        .overflow_hidden()
                        .children(badges::task_badges(t, env, true))
                        .children(badges::task_marks(t, env, true)),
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
        .when_some(wait_reason(t, 16.5, false), |d, w| {
            d.child(div().mt(px(4.)).child(w))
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
                    .id("progress")
                    .child(huntaway_a11y::open(
                        Node::new(Role::Generic)
                            .title(format!("{} of {} tasks done", p.done, p.total)),
                    ))
                    .tooltip(huntaway_widgets::tooltip::text(format!(
                        "{} of {} tasks done",
                        p.done, p.total
                    )))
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
        .when(ringed, |d| d.child(ring(theme::accent().into(), 1.)))
        .when(picked, |d| d.child(ring(theme::accent().into(), 2.)));
    interactive(card, t, env, &key, from_reminders, focus).a11y(opens(
        task_node(t, picked),
        focus,
        open,
    ))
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

/// `node` as a button that opens its task, with the keyboard on it while `focus` has it (`opensTask`), which the page's
/// focus gives it.
pub fn opens(node: Node, focus: &FocusHandle, open: bool) -> Node {
    let takes = focus.clone();
    let node = node
        .attr("role", "button")
        .attr("tabindex", "0")
        .focus(focus)
        .handler(move |request, window, cx| {
            if matches!(request, huntaway_a11y::Request::Focus) {
                takes.focus(window, cx);
            }
        });
    if open {
        node.attr("aria-current", "true")
    } else {
        node
    }
}

/// A dot on a task that came into In review and hasn't been opened since (`NewInReview`, HE-65).
fn new_in_review() -> gpui::Stateful<Div> {
    let title = "New in review: not opened since it came here";
    div()
        .id("new-in-review")
        .child(huntaway_a11y::open(
            Node::new(Role::Image).name("New in review").title(title),
        ))
        .tooltip(huntaway_widgets::tooltip::text(title))
        .size(px(8.))
        .flex_none()
        .rounded_full()
        .bg(theme::status(huntaway_widgets::Status::InReview))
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
pub fn task_row(t: &HTask, env: &CardEnv) -> impl IntoElement {
    let (t, env) = (t.clone(), env.clone());
    let id = SharedString::from(format!("row-focus-{}", t.id));
    focus::stop(id, move |focus, window, _| {
        row(&t, &env, &focus, window).into_any_element()
    })
}

fn row(t: &HTask, env: &CardEnv, focus: &FocusHandle, window: &Window) -> impl IntoElement {
    let ringed = focus::visible(focus, window);
    let key = key_of(&env.board, t);
    let open = env.open.as_deref() == Some(t.id.as_str());
    let unread = model::unread_in_review(t);
    let picked = env.picked.contains(&t.id);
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
            d.child(new_in_review().absolute().top(px(-2.)).right(px(-4.)))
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
        .when_some(wait_reason(t, 18., true), |d, w| {
            d.child(div().mt(px(2.)).child(w))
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
        .children(badges::task_marks(t, env, false))
        .children(badges::task_badges(t, env, false))
        .children(run.map(|r| {
            // What it waits for, or runs behind it, when hovered (`RunState`).
            let title = model::background_idle(t)
                .map(model::idle_title)
                .or_else(|| model::agent_waiting(t).map(model::wait_title));
            let el = run_state(window, r, 11.5).id("run");
            match title {
                Some(title) => el
                    .child(huntaway_a11y::open(
                        Node::new(Role::Text).title(title.clone()),
                    ))
                    .tooltip(huntaway_widgets::tooltip::text(title)),
                None => el,
            }
        }))
        .children(resolution.map(|r| {
            let (i, c, label) = resolution_style(r);
            let title = format!("Resolution: {label}");
            div()
                .id("resolution")
                .child(huntaway_a11y::open(
                    Node::new(Role::Text).title(title.clone()),
                ))
                .tooltip(huntaway_widgets::tooltip::text(title))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .text_color(c)
                .child(icon(i, 11., c))
                .child(huntaway_a11y::text(label))
        }))
        .children(links_row(t, env, true))
        .child(badges::agent_icon(t, env, 12.))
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
        .when(ringed, |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .border_1()
                    .border_color(theme::accent()),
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
    interactive(row, t, env, &key, false, focus).a11y(opens(task_node(t, picked), focus, open))
}
