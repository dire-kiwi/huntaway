//! The Stack card (StackCard.tsx): a pile with what the stack is for, what its landing waits on and what's wrong, and a
//! bar with a part for each level, named by its title, never its key. Also a spread level's tab, which gathers the
//! stack again, and the header's switch, which gathers or spreads them all.

use gpui::{
    AnyElement, App, Entity, FocusHandle, FontWeight, HighlightStyle, Hsla, IntoElement,
    ParentElement, SharedString, Styled, StyledText, Window, div, prelude::*, px,
};
use huntaway_a11y::{Node, Role};
use huntaway_protocol::domain::{
    Resolution, Status as WireStatus, TaskKind, TaskRestack, TaskType,
};
use huntaway_widgets::status::running_dot;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::{Icon, Status, focus, icon, tooltip};

use super::entries::Gathered;
use super::{
    MergeCheck, Stack, T, Tasks, failed_checks, is_merged, lands_next, merge_awaits_approval,
    merge_check, named, names_of, next_why, open_main, stack_column, stack_name, stack_run,
    stack_title, stacked_below_id, status_of,
};
use crate::extras::Extras;

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Muted,
    Attention,
    Failed,
    Faint,
}

struct Note {
    tone: Tone,
    icon: Icon,
    icon_color: Option<Hsla>,
    /// The text, and the part of it in the text's colour (the next level's name).
    text: String,
    strong: Option<std::ops::Range<usize>>,
    title: Option<String>,
    /// The level a click on it opens.
    opens: Option<String>,
}

impl Note {
    fn new(tone: Tone, icon: Icon, icon_color: Option<Hsla>, text: impl Into<String>) -> Self {
        Note {
            tone,
            icon,
            icon_color,
            text: text.into(),
            strong: None,
            title: None,
            opens: None,
        }
    }
    fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }
    fn opens(mut self, t: &T) -> Self {
        self.opens = Some(t.id.clone());
        self
    }
}

/// How many problem lines the card lists before it counts the rest.
const MAX_PROBLEMS: usize = 3;

/// The card's lines (`stackNotes`): the stack's merge run, approvals, what's wrong, what lands next, whether it can
/// merge, and the filters.
fn notes(s: &Stack, all: &Tasks, check: &MergeCheck, hidden: usize, narrow: bool) -> Vec<Note> {
    let mut notes = Vec::new();
    let open: Vec<&T> = s.tasks().filter(|t| t.status != WireStatus::Done).collect();
    let run = stack_run(s);
    let merge: Hsla = theme::status(Status::ReadyForMerge).into();
    let attention: Hsla = theme::status(Status::NeedsAttention).into();
    if run.is_some() {
        notes.push(Note::new(
            Tone::Muted,
            Icon::GitMerge,
            Some(merge),
            format!(
                "Merging the stack: {} of {} landed",
                s.main.iter().filter(|t| is_merged(t)).count(),
                s.main.len()
            ),
        ).title("Its levels merge bottom first, as one run of the merge queue: nothing else merges between them"));
    }
    let approvals: Vec<&&T> = open.iter().filter(|t| merge_awaits_approval(t)).collect();
    if let Some(first) = approvals.first() {
        notes.push(
            Note::new(
                Tone::Muted,
                Icon::ShieldQuestionMark,
                Some(merge),
                if approvals.len() == 1 {
                    format!("{}: its merge needs your approval", named(approvals[0]))
                } else {
                    format!("{} merges need your approval", approvals.len())
                },
            )
            .title("Each level's merge is approved on its own, in its thread")
            .opens(first),
        );
    }
    let mut problems = Vec::new();
    for t in &open {
        if t.status == WireStatus::NeedsAttention {
            let mut n = Note::new(
                Tone::Attention,
                Icon::CircleAlert,
                Some(attention),
                format!("{} needs your attention", named(t)),
            );
            n.title = t.attention_reason.clone();
            problems.push(n.opens(t));
        }
        if t.restack == Some(TaskRestack::Conflict) {
            problems.push(Note::new(
                Tone::Attention,
                Icon::CircleAlert,
                Some(attention),
                format!("{}: restack conflict", named(t)),
            )
            .title("The level below is merged, but the board couldn't restack this onto where it went: its agent is asked to")
            .opens(t));
        }
        if let Some(below) = stacked_below_id(t) {
            let gone = all.get(below);
            if gone.is_none_or(|g| g.status == WireStatus::Done && !is_merged(g)) {
                problems.push(
                    Note::new(
                        Tone::Attention,
                        Icon::CircleAlert,
                        Some(attention),
                        format!("{} waits for you to choose where it goes", named(t)),
                    )
                    .title(format!(
                        "The level below it was {}: choose where it goes now in its sidebar",
                        if gone.is_some() {
                            "closed without being merged"
                        } else {
                            "deleted"
                        }
                    ))
                    .opens(t),
                );
            }
        }
        if let Some((failed, more)) = failed_checks(t) {
            let n = failed.len() as i64 + more;
            problems.push(
                Note::new(
                    Tone::Failed,
                    Icon::CircleX,
                    None,
                    format!(
                        "{}: {n} check{} failed",
                        named(t),
                        if n == 1 { "" } else { "s" }
                    ),
                )
                .title(failed.join(", "))
                .opens(t),
            );
        }
    }
    let many = problems.len() > MAX_PROBLEMS;
    let n_problems = problems.len();
    notes.extend(
        problems
            .into_iter()
            .take(if many { MAX_PROBLEMS - 1 } else { MAX_PROBLEMS }),
    );
    if many {
        notes.push(Note::new(
            Tone::Attention,
            Icon::CircleAlert,
            None,
            format!(
                "and {} more things to see to",
                n_problems - MAX_PROBLEMS + 1
            ),
        ));
    }
    let next = lands_next(s);
    if open.is_empty() {
        notes.push(Note::new(
            Tone::Muted,
            Icon::CheckCheck,
            Some(theme::status(Status::Done).into()),
            if s.tasks().all(|t| is_merged(t)) {
                "Every level has landed"
            } else {
                "Every level is done"
            },
        ));
    } else if let Some(n) = next.filter(|n| {
        run.is_none() && n.status != WireStatus::NeedsAttention && !merge_awaits_approval(n)
    }) {
        let name = named(n);
        let mut next = Note::new(
            Tone::Muted,
            Icon::Layers,
            Some(theme::status(status_of(n)).into()),
            format!("{name} lands next: {}", next_why(n)),
        );
        next.strong = Some(0..name.len());
        notes.push(next.opens(n));
    } else if next.is_none() {
        notes.push(Note::new(
            Tone::Muted,
            Icon::Layers,
            None,
            "Its main line has landed: the tasks beside it land on their own",
        ));
    }
    if run.is_none() && !open_main(s).is_empty() {
        let near = matches!(
            stack_column(s),
            WireStatus::InReview | WireStatus::ReadyForMerge
        );
        if check.ok {
            notes.push(
                Note::new(
                    Tone::Muted,
                    Icon::GitMerge,
                    Some(merge),
                    if narrow {
                        "Ready to merge the whole stack: Merge the stack in its menu"
                    } else {
                        "Ready to merge the whole stack: drag it to Ready for merge"
                    },
                )
                .title("Its levels then merge bottom first, as one run of the merge queue"),
            );
        } else if near && !check.waiting.is_empty() {
            let waiting: Vec<&T> = check
                .waiting
                .iter()
                .filter_map(|id| s.tasks().find(|t| &t.id == id))
                .collect();
            let mut n = Note::new(
                Tone::Faint,
                Icon::GitMerge,
                None,
                format!(
                    "To merge the stack: {} {} through review yet",
                    names_of(&waiting, 3),
                    if waiting.len() == 1 {
                        "isn't"
                    } else {
                        "aren't"
                    }
                ),
            );
            n.title = check.reason.clone();
            notes.push(n);
        }
    }
    if hidden > 0 {
        notes.push(Note::new(
            Tone::Faint,
            Icon::ListFilter,
            None,
            format!(
                "{hidden} of its levels {} match the filters",
                if hidden == 1 { "doesn't" } else { "don't" }
            ),
        ));
    }
    notes
}

/// A part of the bar for each level, in landing order, in its status colour; a gap, then the tasks beside it. Each is a
/// button named for its level (`labels`, by id), which opens it.
fn stack_bar(
    s: &Stack,
    labels: Vec<(String, String)>,
    app: &Entity<crate::app::AppState>,
) -> impl IntoElement {
    let label_of = |id: &str| {
        labels
            .iter()
            .find(|(i, _)| i == id)
            .map(|(_, l)| l.clone())
            .unwrap_or_default()
    };
    let part = |t: &T| {
        let label = label_of(&t.id);
        let (app, id) = (app.clone(), t.id.clone());
        let closed = t.status == WireStatus::Done && !is_merged(t);
        let st = status_of(t);
        let color: Hsla = if closed {
            theme::line_strong().into()
        } else {
            theme::status(st).into()
        };
        let faded = !t.running && matches!(st, Status::Todo | Status::Backlog);
        div()
            .id(SharedString::from(format!("stack-part-{}", t.id)))
            .child(huntaway_a11y::open(
                Node::new(Role::Button)
                    .name(label.clone())
                    .title(label.clone())
                    .attr("data-part", t.id.clone()),
            ))
            .tooltip(tooltip::text(label))
            .map(focus::button)
            .flex_1()
            .min_w_0()
            .my(px(-4.))
            .py(px(4.))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                app.update(cx, |a, cx| a.open_task(&id, cx));
            })
            .child(
                div()
                    .h(px(6.))
                    .rounded_full()
                    .bg(if faded { alpha(color, 0.45) } else { color })
                    .when(failed_checks(t).is_some(), |d| {
                        d.border_1().border_color(theme::tw::red_400())
                    }),
            )
    };
    div()
        .mt(px(12.))
        .flex()
        .items_center()
        .gap(px(3.))
        .children(s.main.iter().map(part))
        .when(!s.beside.is_empty(), |d| {
            d.child(
                div()
                    .mx(px(4.))
                    .size(px(4.))
                    .flex_none()
                    .rounded_full()
                    .bg(theme::line_strong()),
            )
            .children(s.beside.iter().map(part))
        })
}

const SPREAD_TITLE: &str = "Spread the stack: show its levels' own cards";

/// A small square button on the card's header (`h-6 w-6 rounded-md border bg-raised`).
fn header_button(
    id: SharedString,
    ic: Icon,
    color: Hsla,
    border: Hsla,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .my(px(-4.))
        .size(px(24.))
        .rounded(px(6.))
        .border_1()
        .border_color(border)
        .bg(theme::raised())
        .cursor_pointer()
        .map(focus::button)
        .child(icon(ic, 13., color))
}

/// A gathered stack being dragged (to Ready for merge, which merges it whole).
#[derive(Clone, Debug)]
pub struct DraggedStack {
    pub key: String,
    pub title: String,
    pub width: f32,
}

impl gpui::Render for DraggedStack {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .w(px(self.width))
            .opacity(0.75)
            .rounded(px(8.))
            .border_1()
            .border_color(alpha(theme::accent(), 0.45))
            .bg(theme::raised())
            .p(px(12.))
            .font_family(theme::SANS)
            .flex()
            .items_center()
            .gap(px(6.))
            .child(icon(Icon::Layers, 12., theme::accent()))
            .child(
                div()
                    .text_px(13.)
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(self.title.clone())),
            )
    }
}

/// A level's name in a bar part's label: its key, as the board shows it.
fn part_label(e: &Extras, t: &T) -> String {
    let st = match status_of(t) {
        Status::Backlog => "Backlog",
        Status::Todo => "To do",
        Status::InProgress => "In progress",
        Status::NeedsAttention => "Needs attention",
        Status::InReview => "In review",
        Status::ReadyForMerge => "Ready for merge",
        Status::Done => match t.resolution {
            Some(Resolution::WontFix) => "Won't fix",
            Some(Resolution::NotDone) => "Not done",
            _ => "Done",
        },
    };
    format!(
        "{} {} · {st}{}{}",
        e.key_of(t),
        t.title,
        if t.running {
            ", its agent is working"
        } else {
            ""
        },
        if failed_checks(t).is_some() {
            ", checks failed"
        } else {
            ""
        }
    )
}

/// The level a click on the card opens: the one that lands next, else its top, else its bottom.
fn opens(s: &Stack) -> &T {
    lands_next(s).or(s.main.last()).unwrap_or(&s.bottom)
}

/// A gathered stack's card on the kanban board (`StackCard`): a click opens the level that lands next, a right-click
/// (or its menu button, on a phone) its menu, and it's dragged to Ready for merge to merge it whole.
///
/// `anchor` is the level whose place in the column it takes, which a task dropped above it goes before.
pub fn stack_card(
    this: &Entity<Extras>,
    g: &Gathered,
    anchor: &T,
    env: &crate::board::card::CardEnv,
) -> AnyElement {
    let id = SharedString::from(format!("stack-focus-{}", g.stack.key));
    let (this, g, anchor, env) = (this.clone(), g.clone(), anchor.clone(), env.clone());
    focus::stop(id, move |focus, window, cx| {
        drawn_card(&this, &g, &anchor, &env, &focus, window, cx)
    })
    .into_any_element()
}

fn drawn_card(
    this: &Entity<Extras>,
    g: &Gathered,
    anchor: &T,
    env: &crate::board::card::CardEnv,
    focus: &FocusHandle,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let s = &g.stack;
    let view = env.view.clone();
    let app = env.app.clone();
    let panel = env.open.clone();
    let e = this.read(cx);
    let narrow = huntaway_widgets::narrow(window) || huntaway_widgets::touch();
    let thread = e.board.tasks.values().find(|t| {
        t.kind == TaskKind::Task
            && t.task_type == Some(TaskType::Stack)
            && t.host_id == s.bottom.host_id
            && t.parent_id.as_deref().is_some_and(|p| s.has(p))
    });
    let thread_asks = thread.is_some_and(|t| t.status == WireStatus::NeedsAttention);
    let attention = thread_asks || s.tasks().any(|t| t.status == WireStatus::NeedsAttention);
    let running = thread.is_some_and(|t| t.running) || s.tasks().any(|t| t.running);
    // Levels that came into In review and haven't been opened since (HE-65).
    let fresh: Vec<&str> = s
        .tasks()
        .filter(|t| t.status == WireStatus::InReview && t.review_unread == Some(true))
        .map(|t| t.title.as_str())
        .collect();
    let fresh = (!fresh.is_empty())
        .then(|| format!("New in review, not opened since: {}", fresh.join(", ")));
    let check = merge_check(s, &env.board.tasks);
    let notes = notes(s, &env.board.tasks, &check, g.hidden, narrow);
    let description = s
        .bottom
        .stack_description
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_string);
    let title = stack_title(s);
    let levels = if s.beside.is_empty() {
        format!("{} levels", s.main.len())
    } else {
        format!("{} levels +{} beside", s.main.len(), s.beside.len())
    };
    let key = s.key.clone();
    let opens_task = opens(s).clone();
    let open = panel.as_deref().is_some_and(|id| s.has(id));
    let draggable = !open_main(s).is_empty() && !narrow;
    let parts: Vec<(String, String)> = s
        .tasks()
        .map(|t| (t.id.clone(), part_label(e, t)))
        .collect();
    let on_open = {
        let app = app.clone();
        let id = opens_task.id.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            app.update(cx, |a, cx| a.open_task(&id, cx));
        }
    };
    let on_menu = {
        let (view, key) = (view.clone(), key.clone());
        move |e: &gpui::MouseDownEvent, window: &mut Window, cx: &mut App| {
            if e.modifiers.control {
                return;
            }
            cx.stop_propagation();
            view.update(cx, |b, cx| b.open_stack_menu(&key, e.position, window, cx));
        }
    };
    let on_thread = {
        let (view, key) = (view.clone(), key.clone());
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            view.update(cx, |b, cx| b.open_stack_thread(&key, cx));
        }
    };
    let menu_button = {
        let (view, key) = (view.clone(), key.clone());
        move |e: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            let at = e.position();
            view.update(cx, |b, cx| b.open_stack_menu(&key, at, window, cx));
        }
    };
    let drag = DraggedStack {
        key: key.clone(),
        title: title.clone(),
        width: 0.,
    };
    let places = env.places.clone();
    let spread = {
        let this = this.clone();
        let key = key.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            this.update(cx, |e, cx| e.set_gathered(&key, false, cx));
        }
    };
    let pile = |inset: f32, bottom: f32| {
        div()
            .absolute()
            .left(px(inset))
            .right(px(inset))
            .bottom(px(bottom))
            .h(px(20.))
            .rounded_b(px(8.))
            .border_1()
            .border_color(theme::line_strong())
            .bg(theme::panel_2())
    };
    let tone_color = |tone: Tone| -> Hsla {
        match tone {
            Tone::Muted => theme::muted().into(),
            Tone::Attention => alpha(theme::tw::amber_200(), 0.9),
            Tone::Failed => theme::tw::red_400().into(),
            Tone::Faint => theme::faint().into(),
        }
    };
    let stack_node = Node::new(Role::Generic)
        .key(format!("stack:{key}"))
        .attr("data-stack", key.clone())
        .attr("data-drop-before", anchor.id.clone());
    let card_title = format!("Opens {}", opens_task.title);
    let card_node = crate::board::card::opens(
        Node::new(Role::Button)
            .name(format!("Stack: {title}"))
            .title(card_title.clone()),
        focus,
        open,
    );
    let pressed = {
        let (view, key) = (view.clone(), key.clone());
        crate::parts::Places::long_press(move |at, window, cx| {
            view.update(cx, |b, cx| b.open_stack_menu(&key, at, window, cx));
        })
    };
    let thread_title = if thread_asks {
        "The stack's thread is asking you something"
    } else {
        "The stack's thread: message it to restack the stack, or anything else about the stack as a whole"
    };
    div()
        .id(SharedString::from(format!("stack-{key}")))
        .child(huntaway_a11y::open(stack_node))
        .flex_none()
        .relative()
        .pb(px(12.))
        .child(pile(16., 0.))
        .child(pile(8., 6.))
        .child(
            div()
                .id(SharedString::from(format!("stack-card-{key}")))
                .child(huntaway_a11y::open(card_node))
                .child(places.measure(format!("stack-of:{}", anchor.id)))
                .track_focus(focus)
                .focus_visible(huntaway_widgets::controls::focus_ring)
                .tooltip(tooltip::text(card_title))
                .on_click(on_open)
                .on_mouse_down(gpui::MouseButton::Right, on_menu)
                .when(draggable, |d| {
                    let places = places.clone();
                    let anchor = anchor.id.clone();
                    d.on_drag(drag, move |d, _, _, cx| {
                        let mut d = d.clone();
                        d.width = places
                            .get(&format!("stack-of:{anchor}"))
                            .map_or(220., |b| f32::from(b.size.width));
                        cx.new(|_| d)
                    })
                })
                .when(open, |d| d.bg(theme::raised()))
                .relative()
                .rounded(px(8.))
                .border_1()
                .border_color(if attention {
                    alpha(theme::status(Status::NeedsAttention), 0.45)
                } else {
                    alpha(theme::accent(), 0.45)
                })
                .bg(theme::panel_2())
                .p(px(12.))
                .cursor_pointer()
                .hover(|st| st.bg(theme::raised()))
                .child(
                    div()
                        .mb(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_px(11.)
                        .line_height(px(16.5))
                        .text_color(theme::faint())
                        .child(icon(Icon::Layers, 12., theme::accent()))
                        .child(
                            div()
                                .flex_none()
                                .text_color(theme::accent())
                                .child(stack_name(s)),
                        )
                        .child(div().truncate().child(huntaway_a11y::text(levels)))
                        .child(
                            div()
                                .ml_auto()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(6.))
                                .when_some(fresh, |d, title| {
                                    d.child(
                                        div()
                                            .id("new-in-review")
                                            .child(huntaway_a11y::open(
                                                Node::new(Role::Image)
                                                    .name("New in review")
                                                    .title(title.clone()),
                                            ))
                                            .tooltip(tooltip::text(title))
                                            .size(px(8.))
                                            .rounded_full()
                                            .bg(theme::status(Status::InReview)),
                                    )
                                })
                                .when(running, |d| d.child(running_dot()))
                                .child(
                                    header_button(
                                        format!("stack-thread-{key}").into(),
                                        Icon::MessagesSquare,
                                        if thread_asks {
                                            theme::status(Status::NeedsAttention).into()
                                        } else {
                                            theme::muted().into()
                                        },
                                        if thread_asks {
                                            alpha(theme::status(Status::NeedsAttention), 0.6)
                                        } else {
                                            theme::line_strong().into()
                                        },
                                    )
                                    .child(huntaway_a11y::open(
                                        Node::new(Role::Button)
                                            .name("Open the stack's thread")
                                            .title(thread_title),
                                    ))
                                    .tooltip(tooltip::text(thread_title))
                                    .on_click(on_thread),
                                )
                                .child(
                                    header_button(
                                        format!("stack-spread-{key}").into(),
                                        Icon::UnfoldVertical,
                                        theme::muted().into(),
                                        theme::line_strong().into(),
                                    )
                                    .child(huntaway_a11y::open(
                                        Node::new(Role::Button)
                                            .name("Spread the stack")
                                            .title(SPREAD_TITLE),
                                    ))
                                    .tooltip(tooltip::text(SPREAD_TITLE))
                                    .on_click(spread),
                                )
                                .when(narrow, |d| {
                                    d.child(
                                        div()
                                            .id(SharedString::from(format!("stack-menu-{key}")))
                                            .child(huntaway_a11y::open(
                                                Node::new(Role::Button)
                                                    .name("Stack menu")
                                                    .title("Stack menu")
                                                    .attr("aria-haspopup", "menu"),
                                            ))
                                            .flex()
                                            .flex_none()
                                            .items_center()
                                            .justify_center()
                                            .my(px(-8.))
                                            .mr(px(-8.))
                                            .size(px(32.))
                                            .rounded(px(6.))
                                            .map(focus::button)
                                            .cursor_pointer()
                                            .hover(|st| st.bg(theme::white(0.05)))
                                            .child(icon(Icon::Ellipsis, 16., theme::faint()))
                                            .on_click(menu_button),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .text_px(13.)
                        .line_height(px(17.875))
                        .text_color(theme::fg())
                        .child(huntaway_a11y::text(title)),
                )
                .when_some(description, |d, desc| {
                    d.child(
                        div()
                            .mt(px(4.))
                            .text_px(12.)
                            .line_height(px(16.5))
                            .text_color(theme::muted())
                            .line_clamp(3)
                            .child(huntaway_a11y::text(desc)),
                    )
                })
                .when(!notes.is_empty(), |d| {
                    d.child(
                        div()
                            .id("stack-notes")
                            .child(huntaway_a11y::open(Node::new(Role::List)))
                            .mt(px(10.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .text_px(11.5)
                            .line_height(px(15.8125))
                            .children(notes.into_iter().enumerate().map(|(i, n)| {
                                let color = tone_color(n.tone);
                                let text =
                                    StyledText::new(n.text).with_highlights(n.strong.map(|r| {
                                        (
                                            r,
                                            HighlightStyle {
                                                color: Some(theme::fg().into()),
                                                ..Default::default()
                                            },
                                        )
                                    }));
                                let text = huntaway_a11y::styled(text);
                                let text = match n.opens {
                                    // A line about a level opens it.
                                    Some(id) => {
                                        let app = app.clone();
                                        div()
                                            .id(SharedString::from(format!("note-opens-{id}")))
                                            .child(huntaway_a11y::open(Node::new(Role::Button)))
                                            .min_w_0()
                                            .cursor_pointer()
                                            .hover(|st| st.underline())
                                            .map(focus::button)
                                            .on_click(move |_, _, cx| {
                                                cx.stop_propagation();
                                                app.update(cx, |a, cx| a.open_task(&id, cx));
                                            })
                                            .child(text)
                                            .into_any_element()
                                    }
                                    None => div().min_w_0().child(text).into_any_element(),
                                };
                                let mut node = Node::new(Role::ListItem);
                                if let Some(title) = &n.title {
                                    node = node.title(title.clone());
                                }
                                div()
                                    .id(i)
                                    .child(huntaway_a11y::open(node))
                                    .when_some(n.title, |d, title| d.tooltip(tooltip::text(title)))
                                    .flex()
                                    .items_start()
                                    .gap(px(6.))
                                    .text_color(color)
                                    .child(div().mt(px(2.)).flex_none().child(icon(
                                        n.icon,
                                        12.,
                                        n.icon_color.unwrap_or(color),
                                    )))
                                    .child(text)
                            })),
                    )
                })
                .child(stack_bar(s, parts, &app))
                // Over its buttons, whose tooltips a long press would show.
                .child(pressed),
        )
        .into_any_element()
}

/// On a card of a spread stack: its place in the stack ("2 of 3", or "beside"), and the button that gathers it again
/// (`StackTab`). The card under it is pushed down 10px.
pub fn stack_tab(this: &Entity<Extras>, s: &Stack, task_id: &str) -> AnyElement {
    let i = s.main.iter().position(|t| t.id == task_id);
    let label = match i {
        Some(i) => format!("{} of {}", i + 1, s.main.len()),
        None => "beside".into(),
    };
    let tip = match i {
        Some(i) => format!(
            "Level {} of {} of the stack “{}”. Gather the stack into one card",
            i + 1,
            s.main.len(),
            stack_title(s)
        ),
        None => format!(
            "Beside the stack “{}”: it lands on its own. Gather the stack into one card",
            stack_title(s)
        ),
    };
    let key = s.key.clone();
    let this = this.clone();
    div()
        .id(SharedString::from(format!("stack-tab-{task_id}")))
        .child(huntaway_a11y::open(
            Node::new(Role::Button)
                .name("Gather the stack")
                .title(tip.clone()),
        ))
        .tooltip(tooltip::text(tip))
        .map(focus::button)
        .absolute()
        .top(px(1.))
        .right(px(8.))
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(18.))
        .px(px(6.))
        .rounded_full()
        .border_1()
        .border_color(alpha(theme::accent(), 0.5))
        .bg(gpui::rgb(0x1b1b30))
        .text_px(10.)
        .line_height(px(15.))
        .font_weight(FontWeight::NORMAL)
        .text_color(theme::accent())
        .cursor_pointer()
        .child(icon(Icon::Layers, 10., theme::accent()))
        .child(huntaway_a11y::text(label))
        .child(icon(Icon::FoldVertical, 10., alpha(theme::accent(), 0.7)))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            this.update(cx, |e, cx| e.set_gathered(&key, true, cx));
        })
        .into_any_element()
}

/// The top bar's switch that gathers or spreads every stack at once (`StacksSwitch`).
/// Labelled where the board is roomy (`WIDE_VIEWS`: 1500px beside the sidebar).
pub fn stacks_switch(this: &Entity<Extras>, labelled: bool, narrow: bool, cx: &App) -> AnyElement {
    let gathered = this.read(cx).gathered;
    let this = this.clone();
    div()
            .id("stacks-switch")
            .child(huntaway_a11y::open(
                Node::new(Role::Switch)
                    .name("Stacks gathered")
                    .checked(gathered)
                    .title(if gathered {
                        "Stacks are gathered into one card each: spread them all into their levels' cards"
                    } else {
                        "Gather each stack into one card"
                    }),
            ))
            .mr(px(4.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(if narrow { 36. } else { 28. }))
            .px(px(8.))
            .rounded(px(6.))
            .border_1()
            .text_tw_xs()
            .when(gathered, |d| {
                d.border_color(alpha(theme::accent(), 0.4))
                    .bg(alpha(theme::accent(), 0.08))
                    .text_color(theme::fg())
            })
            .when(!gathered, |d| {
                d.border_color(theme::line()).text_color(theme::muted())
            })
            .cursor_pointer()
            .child(icon(
                Icon::Layers,
                13.,
                if gathered {
                    theme::accent()
                } else {
                    theme::muted()
                },
            ))
            .when(labelled, |d| {
                d.child(huntaway_a11y::text("Stacks gathered"))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(14.))
                    .w(px(24.))
                    .px(px(2.))
                    .rounded_full()
                    .when(gathered, |d| d.justify_end().bg(theme::accent()))
                    .when(!gathered, |d| d.justify_start().bg(theme::line_strong()))
                    .child(div().size(px(10.)).rounded_full().bg(gpui::white())),
            )
            .on_click(move |_, _, cx| {
                this.update(cx, |e, cx| e.gather_all(!gathered, cx));
            })
            .into_any_element()
}
