//! status.tsx's pieces a card and a row show: `StatusIcon`, `StatusBar`, `RunningDot`, `ResolutionBadge`, and the
//! icon and colour of a run's state (`RunState`, `CardState`). What decides which a task shows (its run, its wait)
//! is the client's (huntaway-client); these draw it.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, Div, FontWeight, IntoElement, SharedString, Svg, Window, div,
    prelude::*, px,
};

use crate::a11y::{A11yExt as _, Node, Role};
use crate::text::{TextStyles, sized_text};
use crate::theme::{self, tw};
use crate::{Icon, Status, asset_icon, icon};

/// The asset of `StatusIcon` for `status` at `size` px (11 to 14): assets/icons/gen-status.mjs draws them as the web UI
/// does.
pub fn icon_path(status: Status, size: u32) -> String {
    format!("icons/status-{}-{}.svg", status.id(), size.clamp(11, 14))
}

/// A column's icon (`StatusIcon`): a ring, filled as far as the column is along, in the column's colour.
pub fn status_icon(status: Status, size: u32) -> Svg {
    asset_icon(icon_path(status, size), size as f32, theme::status(status))
}

/// The columns a profile's status bar counts, in its order.
const BAR_STATUSES: [(Status, &str); 4] = [
    (Status::InProgress, "in progress"),
    (Status::NeedsAttention, "need attention"),
    (Status::InReview, "in review"),
    (Status::ReadyForMerge, "merging or waiting to merge"),
];

/// How many tasks are in each of the working columns, as a rounded bar of coloured segments with the counts in them
/// (`StatusBar`). A column with none has no segment, and with none at all there's no bar (`None`).
pub fn status_bar(count: impl Fn(Status) -> usize) -> Option<gpui::Stateful<Div>> {
    let shown: Vec<(Status, usize, &str)> = BAR_STATUSES
        .iter()
        .map(|&(s, label)| (s, count(s), label))
        .filter(|(_, n, _)| *n > 0)
        .collect();
    if shown.is_empty() {
        return None;
    }
    let summary = shown
        .iter()
        .map(|(_, n, label)| format!("{n} {label}"))
        .collect::<Vec<_>>()
        .join(", ");
    let last = shown.len() - 1;
    Some(
        div()
            .id("status-bar")
            .flex()
            .flex_none()
            .h(px(18.))
            .role(gpui::Role::Image)
            .aria_label(SharedString::from(summary.clone()))
            .child(crate::a11y::open(
                Node::new(Role::Image).name(summary.clone()).title(summary),
            ))
            .children(shown.into_iter().enumerate().map(|(i, (s, n, _))| {
                div()
                    // GPUI clips to a box's edges, not its corners: the segments at the ends have the bar's.
                    .when(i == 0, |d| d.rounded_l(px(6.)))
                    .when(i == last, |d| d.rounded_r(px(6.)))
                    .flex()
                    .min_w(px(18.))
                    .items_center()
                    .justify_center()
                    .px(px(6.))
                    .text_px(10.5)
                    .leading(1.)
                    .semibold()
                    .text_color(theme::on_status())
                    .bg(theme::status(s))
                    .child(crate::a11y::text(n.to_string()))
                    .a11y(Node::new(Role::Text).attr("data-status", s.id()))
            }))
            .child(crate::a11y::close()),
    )
}

/// The pulsing dot of a running agent (`RunningDot`): 6px in the in-progress colour, its opacity going from 35% to
/// all and back every 1.4s (`animate-pulse-dot`); still where motion is reduced.
pub fn running_dot() -> gpui::AnyElement {
    let dot = div()
        .flex_none()
        .size(px(6.))
        .rounded_full()
        .bg(theme::status(Status::InProgress));
    if crate::reduced_motion() {
        return dot.into_any_element();
    }
    dot.with_animation(
        "pulse-dot",
        Animation::new(Duration::from_millis(1400)).repeat(),
        |d, t| {
            // ease-in-out between 0.35 at the ends and 1 in the middle.
            let x = if t < 0.5 { t * 2. } else { (1. - t) * 2. };
            let eased = x * x * (3. - 2. * x);
            d.opacity(0.35 + 0.65 * eased)
        },
    )
    .into_any_element()
}

/// How a done task ended (`Resolution`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    Done,
    NotDone,
    WontFix,
}

impl Resolution {
    pub fn label(self) -> &'static str {
        match self {
            Resolution::Done => "Done",
            Resolution::NotDone => "Not done",
            Resolution::WontFix => "Won't fix",
        }
    }

    fn style(self) -> (Icon, gpui::Hsla) {
        match self {
            Resolution::Done => (Icon::CheckCircle2, theme::status(Status::Done).into()),
            Resolution::NotDone => (Icon::CircleSlash, theme::alpha(tw::amber_300(), 0.8)),
            Resolution::WontFix => (Icon::Ban, theme::faint().into()),
        }
    }
}

/// How a done task ended, with its icon (`ResolutionBadge`), at `size` px (the text's, for its width).
pub fn resolution_badge(window: &Window, resolution: Resolution, size: f32) -> Div {
    let (i, color) = resolution.style();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .text_color(color)
        .child(icon(i, 11., color))
        .child(sized_text(
            window,
            resolution.label(),
            theme::SANS,
            size,
            FontWeight::NORMAL,
        ))
}

/// What a running task's agent is doing (`RunState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    Working,
    Merging,
    Summarizing,
    Waiting,
    Idle,
}

/// `RunState`: "working" (or merging, summarizing) with the pulsing dot, or "waiting" or "idle" with their icons; at
/// `size` px (the text's, for its width).
pub fn run_state(window: &Window, run: Run, size: f32) -> Div {
    let row = div().flex().items_center().gap(px(4.)).whitespace_nowrap();
    let text = |t: &'static str| sized_text(window, t, theme::SANS, size, FontWeight::NORMAL);
    match run {
        Run::Idle => row
            .text_color(theme::muted())
            .child(icon(Icon::MonitorPlay, 11., theme::muted()))
            .child(text("idle")),
        Run::Waiting => row
            .text_color(theme::muted())
            .child(icon(Icon::Hourglass, 11., theme::muted()))
            .child(text("waiting")),
        _ => row
            .text_color(theme::status(Status::InProgress))
            .child(running_dot())
            .child(text(match run {
                Run::Merging => "merging",
                Run::Summarizing => "summarizing",
                _ => "working",
            })),
    }
}

/// A badge in a card's status bar: an icon and a short value on one line (`CARD_BADGE`).
pub fn card_badge() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .whitespace_nowrap()
}
