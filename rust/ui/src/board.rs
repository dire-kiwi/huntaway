//! The board screen: the sidebar, the profile's board header and tabs, and the kanban columns of task cards, drawn as
//! the web UI draws them (apps/web/src/components/layout/Sidebar.tsx, board/Board.tsx, board/taskBoard/Columns.tsx,
//! board/TaskCard.tsx). Sizes are the web UI's CSS pixels.

use std::collections::HashMap;

use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, IntoElement, ParentElement, Render, SharedString,
    Styled, Svg, Window, div, img, prelude::*, px, svg,
};

use crate::data::{Fixture, Project, Status, Task, time_ago};
use huntaway_widgets::agent::{Agent, agent_mark};
use huntaway_widgets::status::status_icon;
use huntaway_widgets::theme::{self, alpha, white};

/// The board of the snapshot's first profile, as the web UI's profile page (`/`) shows it.
pub struct BoardView {
    /// What it shows: `None` while it loads.
    fixture: Option<Fixture>,
    /// Why it couldn't load, shown in its place.
    error: Option<String>,
    /// Called once it has drawn a board (the web build marks the page for scripts/ui-compare.mjs).
    on_drawn: Option<Box<dyn FnOnce()>>,
    /// The time the relative times are worked out from: now, unless a page asks for a fixed one.
    now_ms: Option<i64>,
    /// The pens' tabs, stacks, the graph view and the new task dialog (extras.rs). // G2.3/G2.4 hook
    pub extras: Option<gpui::Entity<crate::extras::Extras>>,
}

impl BoardView {
    pub fn new(fixture: Option<Fixture>, now_ms: Option<i64>) -> Self {
        Self {
            fixture,
            error: None,
            on_drawn: None,
            now_ms,
            extras: None, // G2.3/G2.4 hook
        }
    }

    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    pub fn set_fixture(&mut self, fixture: Fixture, cx: &mut Context<Self>) {
        self.fixture = Some(fixture);
        self.error = None;
        cx.notify();
    }

    pub fn set_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error);
        cx.notify();
    }
}

fn now_ms() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The sans at `size` with a line height of 1.5 (the web UI's default), `weight` as the bundled fonts have it: CSS's
/// 500 draws Regular and 600 Bold, as a browser does with a family of only those two.
fn text(size: f32, line_height: f32) -> Div {
    div().text_size(px(size)).line_height(px(line_height))
}

trait Weight: Styled + Sized {
    /// CSS's font-weight 600 (`font-semibold`), which a family of Regular and Bold draws in Bold.
    fn semibold(self) -> Self {
        self.font_weight(FontWeight::BOLD)
    }
}
impl<T: Styled> Weight for T {}

/// An icon of huntaway-widgets' asset source by its file name (lucide's kebab-case name, or one of the marks).
fn icon(name: &str, size: f32, color: impl Into<Hsla>) -> Svg {
    huntaway_widgets::asset_icon(format!("icons/{name}.svg"), size, color)
}

/// A row of the sidebar's navigation (sidebar/NavItem.tsx).
fn nav_item(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    active: bool,
    right: Option<AnyElement>,
) -> impl IntoElement {
    div()
        .id(gpui::ElementId::Name(id.into()))
        .flex()
        .items_center()
        .h(px(32.))
        .w_full()
        .gap(px(10.))
        .px(px(10.))
        .rounded(px(6.))
        .text_size(px(13.))
        .line_height(px(19.5))
        .text_color(if active { theme::fg() } else { theme::muted() })
        .when(active, |d| d.bg(theme::raised()))
        .when(!active, |d| {
            d.hover(|s| s.bg(white(0.04)).text_color(theme::fg()))
        })
        .child(div().flex_none().flex().child(icon))
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
        .children(right)
}

/// A profile's initial in a rounded square (board/Board.tsx's ProfileAvatar).
fn profile_avatar(name: &str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.))
        .rounded(px(4.))
        .bg(alpha(theme::accent(), 0.2))
        .text_color(theme::accent())
        .text_size(px(10.))
        .line_height(px(15.))
        .font_weight(FontWeight::BOLD)
        .child(
            name.chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .to_string(),
        )
}

/// How many tasks are in progress, need attention, are in review or merging, as coloured segments (ui/status.tsx).
fn status_bar(counts: &HashMap<Status, usize>) -> Option<AnyElement> {
    let shown: Vec<_> = [
        Status::InProgress,
        Status::NeedsAttention,
        Status::InReview,
        Status::ReadyForMerge,
    ]
    .into_iter()
    .filter_map(|s| counts.get(&s).filter(|n| **n > 0).map(|n| (s, *n)))
    .collect();
    if shown.is_empty() {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_none()
            .h(px(18.))
            // GPUI clips children to a rectangle, not to a parent's rounded corners: the end segments round their own.
            .children(shown.iter().enumerate().map(|(i, &(s, n))| {
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .min_w(px(18.))
                    .px(px(6.))
                    .bg(theme::status(s))
                    .when(i == 0, |d| d.rounded_l(px(6.)))
                    .when(i + 1 == shown.len(), |d| d.rounded_r(px(6.)))
                    .text_size(px(10.5))
                    .line_height(px(10.5))
                    .semibold()
                    .text_color(theme::on_status())
                    .child(n.to_string())
            }))
            .into_any_element(),
    )
}

/// A count in a pill (sidebar/NavItem.tsx's Badge).
fn badge(n: usize, bg: Hsla, color: impl Into<Hsla>) -> Div {
    div()
        .min_w(px(18.))
        .h(px(18.))
        .px(px(6.))
        .rounded_full()
        .bg(bg)
        .text_color(color)
        .text_size(px(10.5))
        .line_height(px(18.))
        .semibold()
        .flex()
        .justify_center()
        .child(n.to_string())
}

/// What the board shows of the snapshot: its tasks by column, worked out as the web UI's useBoardTasks does.
struct Columns<'a> {
    by_status: HashMap<Status, Vec<&'a Task>>,
    archived: Vec<&'a Task>,
}

impl<'a> Columns<'a> {
    fn new(tasks: impl Iterator<Item = &'a Task>, now: i64) -> Self {
        let mut by_status: HashMap<Status, Vec<&Task>> = HashMap::new();
        let mut archived = Vec::new();
        for t in tasks {
            if t.is_archived(now) {
                archived.push(t);
            } else {
                by_status.entry(t.status).or_default().push(t);
            }
        }
        for list in by_status.values_mut() {
            list.sort_by(|a, b| {
                a.position
                    .total_cmp(&b.position)
                    .then_with(|| a.created_at.cmp(&b.created_at))
            });
        }
        Self {
            by_status,
            archived,
        }
    }

    fn count(&self, s: Status) -> usize {
        self.by_status.get(&s).map_or(0, Vec::len)
    }

    /// The tasks on the board, not counting archived ones (the All tab's count).
    fn total(&self) -> usize {
        self.by_status.values().map(Vec::len).sum::<usize>()
    }
}

impl Render for BoardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = self.now_ms.unwrap_or_else(now_ms);
        let ext = self.extras.clone(); // G2.3/G2.4 hook
        let Some(fixture) = &self.fixture else {
            // As the web UI's BoardLoading, or why it couldn't load.
            return div()
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .bg(theme::bg())
                .font_family(theme::SANS)
                .text_size(px(13.))
                .text_color(if self.error.is_some() {
                    theme::tw::amber_300()
                } else {
                    theme::muted()
                })
                .child(
                    self.error
                        .clone()
                        .unwrap_or_else(|| "Loading the board…".into()),
                );
        };
        if let Some(drawn) = self.on_drawn.take() {
            drawn();
        }
        let snap = &fixture.snapshot;
        let profile = snap.profiles.first();
        let profile_id = profile.map(|p| p.id.as_str());
        let projects: HashMap<&str, &Project> =
            snap.projects.iter().map(|p| (p.id.as_str(), p)).collect();
        let tasks: Vec<&Task> = snap
            .tasks
            .iter()
            .filter(|t| !t.off_board() && Some(t.profile_id.as_str()) == profile_id)
            .collect();
        // The pen tab picked. // G2.3/G2.4 hook
        let shown: Vec<&Task> = tasks
            .iter()
            .copied()
            .filter(|t| {
                ext.as_ref()
                    .is_none_or(|e| e.read(cx).shows_in_columns(&t.id))
            })
            .collect();
        let columns = Columns::new(shown.iter().copied(), now); // G2.3/G2.4 hook

        div()
            .flex()
            .size_full()
            .bg(theme::bg())
            .text_color(theme::fg())
            .font_family(theme::SANS)
            .text_size(px(14.))
            .child(sidebar(fixture, &tasks))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(header(
                        profile.map_or("", |p| p.name.as_str()),
                        snap.projects.len(),
                        &columns,
                        ext.as_ref(), // G2.3/G2.4 hook
                        window,
                        cx,
                    ))
                    .child(match &ext {
                        // G2.3/G2.4 hook
                        Some(e) => crate::pens::tab_bar(e, window, cx),
                        None => tabs(columns.total()).into_any_element(),
                    })
                    .child(
                        ext.as_ref() // G2.3/G2.4 hook
                            .and_then(|e| {
                                crate::extras::graph(e, window.viewport_size().width - px(240.), cx)
                            })
                            .unwrap_or_else(|| {
                                kanban(&columns, &projects, fixture, now, ext.as_ref(), window, cx)
                                    .into_any_element()
                            }),
                    ),
            )
            .children(
                ext.as_ref()
                    .map(|e| crate::extras::overlays(e, cx))
                    .unwrap_or_default(),
            ) // G2.3/G2.4 hook
    }
}

/// The sidebar (layout/Sidebar.tsx): the profile's assistant, the profiles, the plugins' pages and the projects.
fn sidebar(fixture: &Fixture, tasks: &[&Task]) -> impl IntoElement {
    let snap = &fixture.snapshot;
    let profile = snap.profiles.first();
    let mut by_profile: HashMap<Status, usize> = HashMap::new();
    for t in tasks {
        *by_profile.entry(t.status).or_default() += 1;
    }
    let plugins = fixture
        .plugins
        .iter()
        .filter(|p| p.nav.is_some() && p.error.is_none())
        .collect::<Vec<_>>();
    let projects = snap
        .projects
        .iter()
        .filter(|p| p.archived_at.is_none() && Some(&p.profile_id) == profile.map(|p| &p.id));

    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(240.))
        .h_full()
        .border_r_1()
        .border_color(theme::line())
        .bg(theme::panel())
        // The name and the connection's dot.
        .child(
            div()
                .flex()
                .items_center()
                .h(px(48.))
                .px(px(16.))
                .gap(px(8.))
                .child(img("logo.svg").size(px(20.)).flex_none())
                .child(text(13.5, 20.25).semibold().child("Huntaway"))
                .child(
                    div()
                        .ml_auto()
                        .size(px(6.))
                        .rounded_full()
                        .bg(theme::tw::emerald_400()),
                ),
        )
        // The profile's assistant.
        .child(div().px(px(8.)).pb(px(12.)).child(nav_item(
            "assistant",
            icon("bot", 15., theme::muted()),
            "Assistant",
            false,
            None,
        )))
        // The profiles, Analytics and the Guide.
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .px(px(8.))
                .children(profile.map(|p| {
                    nav_item(
                        "profile",
                        profile_avatar(&p.name),
                        p.name.clone(),
                        true,
                        status_bar(&by_profile),
                    )
                }))
                .child(nav_item(
                    "analytics",
                    icon("chart-column", 15., theme::muted()),
                    "Analytics",
                    false,
                    None,
                ))
                .child(nav_item(
                    "guide",
                    icon("circle-question-mark", 15., theme::muted()),
                    "Guide",
                    false,
                    None,
                )),
        )
        .child(
            div()
                .id("sidebar-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .mt(px(16.))
                .px(px(8.))
                // The plugins' pages; the web's block is `empty:hidden`, so none leaves no gap.
                .when(!plugins.is_empty(), |d| {
                    d.child(div().flex().flex_col().gap(px(2.)).pb(px(14.)).children(
                        plugins.iter().map(|p| {
                            nav_item(
                                SharedString::from(format!("plugin-{}", p.id)),
                                icon("blocks", 15., theme::muted()),
                                p.nav.as_ref().map_or(p.name.clone(), |n| n.title.clone()),
                                false,
                                None,
                            )
                        }),
                    ))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px(px(8.))
                        .pb(px(4.))
                        .child(
                            text(11., 16.5)
                                .semibold()
                                .text_color(theme::faint())
                                .child("PROJECTS"),
                        )
                        .child(
                            div()
                                .ml_auto()
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("plus", 14., theme::muted())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .mt(px(2.))
                        .children(projects.map(|p| {
                            let mine = tasks
                                .iter()
                                .filter(|t| t.project_id.as_deref() == Some(&p.id));
                            let ready = mine.clone().filter(|t| t.ready_to_check()).count();
                            let attention =
                                mine.filter(|t| t.status == Status::NeedsAttention).count();
                            let right = div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .when(ready > 0, |d| {
                                    d.child(badge(
                                        ready,
                                        alpha(theme::status(Status::InReview), 0.2),
                                        theme::tw::violet_300(),
                                    ))
                                })
                                .when(attention > 0, |d| {
                                    d.child(badge(
                                        attention,
                                        alpha(theme::status(Status::NeedsAttention), 0.2),
                                        theme::tw::amber_300(),
                                    ))
                                });
                            nav_item(
                                SharedString::from(format!("project-{}", p.id)),
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(18.))
                                    .w(px(28.))
                                    .rounded(px(4.))
                                    .bg(white(0.06))
                                    .font_family(theme::MONO)
                                    .text_size(px(9.5))
                                    .line_height(px(14.25))
                                    .semibold()
                                    .text_color(theme::muted())
                                    .child(p.key.chars().take(3).collect::<String>()),
                                p.name.clone(),
                                false,
                                Some(right.into_any_element()),
                            )
                        })),
                ),
        )
        .child(
            div()
                .border_t_1()
                .border_color(theme::line())
                .p(px(8.))
                .child(nav_item(
                    "settings",
                    icon("settings", 15., theme::muted()),
                    "Settings",
                    false,
                    None,
                )),
        )
}

/// An outlined button in the board's header (a `Button` with an icon, board/BoardControls.tsx).
fn header_button(icon: Svg, label: Option<&str>, count: Option<usize>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(8.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(theme::muted())
        .child(icon)
        .children(label.map(|l| div().child(l.to_string())))
        .children(count.map(|n| div().text_color(theme::faint()).child(n.to_string())))
}

/// The profile board's header: its name and number of projects, then the board's controls (Board.tsx, BoardControls.tsx).
fn header(
    name: &str,
    projects: usize,
    columns: &Columns,
    ext: Option<&gpui::Entity<crate::extras::Extras>>, // G2.3/G2.4 hook
    window: &Window,
    cx: &gpui::App,
) -> impl IntoElement {
    let merging = columns.count(Status::ReadyForMerge);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .h(px(48.))
        .px(px(20.))
        .border_b_1()
        .border_color(theme::line())
        .child(profile_avatar(name))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(8.))
                .child(text(14., 21.).semibold().child(name.to_string()))
                .child(text(11.5, 17.25).text_color(theme::faint()).child(format!(
                    "{projects} project{}",
                    if projects == 1 { "" } else { "s" }
                ))),
        )
        .child(
            div()
                .ml_auto()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(header_button(
                    icon("bell", 13., theme::muted()),
                    None,
                    Some(0),
                ))
                .child(header_button(
                    status_icon(Status::ReadyForMerge, 13),
                    Some("Ready for merge"),
                    Some(merging),
                ))
                .child(
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .w(px(192.))
                        .h(px(28.))
                        .pl(px(28.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::line())
                        .bg(theme::panel())
                        .text_size(px(12.))
                        .text_color(theme::faint())
                        .child(div().absolute().left(px(7.)).top(px(7.5)).child(icon(
                            "search",
                            13.,
                            theme::faint(),
                        )))
                        .child("Search tasks"),
                )
                .child(header_button(
                    icon("list-filter", 13., theme::muted()),
                    Some("Filter"),
                    None,
                ))
                .child(header_button(
                    icon("arrow-up-down", 13., theme::muted()),
                    Some("Sort"),
                    None,
                ))
                .children(ext.and_then(|e| crate::stacks::stacks_switch(e, window, cx))) // G2.3/G2.4 hook
                .child(view_toggle(ext, cx)) // G2.3/G2.4 hook
                .child(
                    div()
                        .id("new-task") // G2.3/G2.4 hook
                        .when_some(ext.cloned(), |d, e| {
                            d.on_click(move |_, window, cx| {
                                crate::extras::open_new_task(
                                    &e,
                                    crate::data::Status::Todo,
                                    window,
                                    cx,
                                )
                            })
                        }) // G2.3/G2.4 hook
                        .ml(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .bg(theme::accent_strong())
                        .text_color(gpui::white())
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .child(icon("plus", 14., gpui::white()))
                        .child("New task"),
                ),
        )
}

/// Board, list, inbox and graph (taskBoard/ViewToggle.tsx), with Board picked.
fn view_toggle(
    ext: Option<&gpui::Entity<crate::extras::Extras>>,
    cx: &gpui::App,
) -> impl IntoElement {
    // The graph view picked, and the switch between it and the board. // G2.3/G2.4 hook
    let graph = ext.is_some_and(|e| e.read(cx).view == crate::extras::View::Graph);
    let pick = |view: crate::extras::View| {
        let e = ext.cloned();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
            if let Some(e) = &e {
                e.update(cx, |e, cx| e.set_view(view, cx));
            }
        }
    };
    let picked = |d: Div, name: &str, label: &str| {
        d.flex()
            .items_center()
            .gap(px(4.))
            .h(px(24.))
            .px(px(8.))
            .rounded(px(4.))
            .bg(theme::raised())
            .text_size(px(12.))
            .line_height(px(16.))
            .child(icon(name, 13., theme::fg()))
            .child(label.to_string())
    };
    let other = |name: &str| {
        div()
            .flex()
            .items_center()
            .h(px(24.))
            .px(px(6.))
            .child(icon(name, 13., theme::muted()))
    };
    if graph {
        return div()
            .flex()
            .items_center()
            .h(px(30.))
            .p(px(2.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .child(
                other("kanban")
                    .id("view-board")
                    .on_click(pick(crate::extras::View::Board)),
            )
            .child(other("list"))
            .child(other("inbox"))
            .child(picked(div(), "network", "Graph"));
    }
    div()
        .flex()
        .items_center()
        .h(px(30.))
        .p(px(2.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(24.))
                .px(px(8.))
                .rounded(px(4.))
                .bg(theme::raised())
                .text_size(px(12.))
                .line_height(px(16.))
                .child(icon("kanban", 13., theme::fg()))
                .child("Board"),
        )
        .child(other("list"))
        .child(other("inbox"))
        .child(
            other("network")
                .id("view-graph")
                .on_click(pick(crate::extras::View::Graph)),
        ) // G2.3/G2.4 hook
}

/// The pens' tabs under the header: All, with how many tasks, and the pens thread (board/Pens.tsx).
fn tabs(total: usize) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_end()
        .h(px(36.))
        .px(px(12.))
        .border_b_1()
        .border_color(theme::line())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(32.))
                .px(px(10.))
                .border_b_2()
                .border_color(theme::accent())
                .child(text(12.5, 18.75).child("All"))
                .child(
                    text(11., 16.5)
                        .text_color(theme::faint())
                        .child(total.to_string()),
                ),
        )
        .child(
            div()
                .h(px(32.))
                .px(px(7.))
                .flex()
                .items_center()
                .child(icon("plus", 14., theme::faint())),
        )
        .child(
            div()
                .ml_auto()
                .self_center()
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(theme::muted())
                .child(icon("messages-square", 14., theme::muted()))
                .child("Pens thread"),
        )
}

fn column_frame(id: Status) -> gpui::Stateful<Div> {
    div()
        .id(SharedString::from(format!("column-{}", id.id())))
        .flex()
        .flex_col()
        .h_full()
        .rounded(px(12.))
        .border_1()
        .border_color(alpha(theme::line(), 0.7))
        .bg(alpha(theme::panel(), 0.5))
}

/// The columns (taskBoard/Columns.tsx's Kanban): a strip for the backlog, which starts closed, then a column for each
/// status but Ready for merge.
fn kanban(
    columns: &Columns,
    projects: &HashMap<&str, &Project>,
    fixture: &Fixture,
    now: i64,
    ext: Option<&gpui::Entity<crate::extras::Extras>>, // G2.3/G2.4 hook
    window: &Window,
    cx: &gpui::App,
) -> impl IntoElement {
    div()
        .id("kanban")
        .flex_1()
        .min_h_0()
        .overflow_x_scroll()
        .child(
            div()
                .flex()
                .h_full()
                .min_w_full()
                .gap(px(12.))
                .p(px(16.))
                .children(Status::COLUMNS.into_iter().map(|s| {
                    if s == Status::Backlog {
                        backlog_strip(columns.count(s)).into_any_element()
                    } else {
                        column(s, columns, projects, fixture, now, ext, window, cx)
                            .into_any_element() // G2.3/G2.4 hook
                    }
                })),
        )
}

fn backlog_strip(count: usize) -> impl IntoElement {
    column_frame(Status::Backlog).w(px(40.)).flex_none().child(
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .pt(px(12.))
            .text_color(theme::muted())
            .child(icon("chevron-right", 14., theme::faint()))
            .child(status_icon(Status::Backlog, 14))
            .child(
                text(12., 18.)
                    .text_color(theme::faint())
                    .child(count.to_string()),
            )
            .child(vertical_text("Backlog")),
    )
}

/// A strip's name written down it, as the web UI's `writing-mode: vertical-rl` (12.5px, a line of 18.75): an SVG of the
/// turned word (vertical.rs), in the text's colour.
fn vertical_text(word: &str) -> impl IntoElement {
    let (w, h) = crate::vertical::size(word, 12.5, 18.75);
    svg()
        .path(SharedString::from(crate::vertical::path(word, 12.5, 18.75)))
        .w(px(w))
        .h(px(h))
        .flex_none()
        .text_color(theme::muted())
}

#[allow(clippy::too_many_arguments)]
fn column(
    s: Status,
    columns: &Columns,
    projects: &HashMap<&str, &Project>,
    fixture: &Fixture,
    now: i64,
    ext: Option<&gpui::Entity<crate::extras::Extras>>, // G2.3/G2.4 hook
    window: &Window,
    cx: &gpui::App,
) -> impl IntoElement {
    let tasks = columns.by_status.get(&s).cloned().unwrap_or_default();
    let can_add = matches!(s, Status::Todo);
    column_frame(s)
        .w(px(240.))
        .min_w(px(240.))
        .flex_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .pt(px(12.))
                .pb(px(7.))
                .child(status_icon(s, 14))
                .child(text(12.5, 18.75).child(s.label()))
                .child(
                    text(12., 18.)
                        .text_color(theme::faint())
                        .child(columns.count(s).to_string()),
                )
                .when(can_add, |d| {
                    d.child(
                        div()
                            .ml_auto()
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("plus", 14., theme::muted()))
                            .id(SharedString::from(format!("add-{}", s.id()))) // G2.3/G2.4 hook
                            .when_some(ext.cloned(), |d, e| {
                                d.on_click(move |_, window, cx| {
                                    crate::extras::open_new_task(&e, s, window, cx)
                                })
                            }),
                    )
                }),
        )
        .child(
            div()
                .id(SharedString::from(format!("cards-{}", s.id())))
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .gap(px(8.))
                .px(px(8.))
                .pt(px(1.))
                .pb(px(12.))
                .children(match ext {
                    // G2.3/G2.4 hook
                    None => tasks
                        .into_iter()
                        .map(|t| {
                            let project = t
                                .project_id
                                .as_deref()
                                .and_then(|id| projects.get(id).copied());
                            card(t, project, fixture, now, vec![]).into_any_element() // G2.3/G2.4 hook
                        })
                        .collect::<Vec<_>>(),
                    Some(e) => crate::extras::column_entries(
                        e,
                        s,
                        tasks,
                        |t: &Task| (t.id.as_str(), t.position, t.created_at.as_str()),
                        cx,
                    )
                    .into_iter()
                    .map(|entry| match entry {
                        crate::extras::Entry::Stack(stack) => {
                            crate::stacks::stack_card(e, &stack, window, cx)
                        }
                        crate::extras::Entry::Card(t) => {
                            let project = t
                                .project_id
                                .as_deref()
                                .and_then(|id| projects.get(id).copied());
                            let tab = crate::stacks::stack_tab(e, &t.id, cx);
                            let label = if e.read(cx).pen_tab.is_empty() {
                                crate::pens::card_label(e, &t.id, cx)
                            } else {
                                None
                            };
                            div()
                                .flex()
                                .flex_col()
                                .flex_none()
                                .relative()
                                .when(tab.is_some(), |d| d.pt(px(10.)))
                                .children(label)
                                .child(card(
                                    t,
                                    project,
                                    fixture,
                                    now,
                                    crate::sets::card_badges(e, &t.id, cx),
                                )) // G2.3/G2.4 hook
                                .children(tab)
                                .into_any_element()
                        }
                    })
                    .collect(),
                })
                .when(s == Status::Done && !columns.archived.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.))
                            .h(px(30.))
                            .rounded(px(6.))
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(theme::faint())
                            .child(icon("archive", 12., theme::faint()))
                            .child(format!("{} archived", columns.archived.len())),
                    )
                }),
        )
}

/// A card's mark for its type and labels: scratch, and plan, artifact or diagram (task/documentInfo.tsx).
fn type_badges(task: &Task) -> Vec<AnyElement> {
    let mut icons = Vec::new();
    if task.is_scratch() {
        icons.push("notebook-pen");
    }
    for l in &task.labels {
        icons.push(match l.as_str() {
            "artifact" => "sparkles",
            "diagram" => "workflow",
            _ => "clipboard-list",
        });
    }
    icons
        .into_iter()
        .map(|i| icon(i, 12., theme::accent()).into_any_element())
        .collect()
}

/// A task's card (board/TaskCard.tsx).
fn card(
    task: &Task,
    project: Option<&Project>,
    fixture: &Fixture,
    now: i64,
    badges: Vec<AnyElement>, // G2.3/G2.4 hook
) -> impl IntoElement {
    let border = match task.status {
        Status::NeedsAttention => alpha(theme::status(Status::NeedsAttention), 0.35),
        _ => theme::line().into(),
    };
    let agent = task
        .claude_config_id
        .as_deref()
        .and_then(|id| fixture.snapshot.configs.iter().find(|c| c.id == id))
        .and_then(|c| c.agent.as_deref())
        .unwrap_or("claude");
    let agent_mark = agent_mark(Agent::parse(agent), 11., theme::muted());
    // The state at the right of the top line, with the time (ui/status.tsx's CardState).
    let (state_icon, state_color): (Option<Svg>, Hsla) = match task.status {
        Status::NeedsAttention => (
            Some(icon(
                "circle-alert",
                11.,
                theme::status(Status::NeedsAttention),
            )),
            theme::status(Status::NeedsAttention).into(),
        ),
        Status::Done if task.resolution.as_deref() == Some("done") => (
            Some(icon("circle-check", 11., theme::status(Status::Done))),
            theme::status(Status::Done).into(),
        ),
        _ => (None, theme::faint().into()),
    };
    let when = match (&task.run_started_at, task.running) {
        (Some(since), true) => {
            crate::data::duration(now - crate::data::parse_time(since).unwrap_or(now))
        }
        _ => time_ago(&task.last_activity_at, now),
    };

    div()
        .id(SharedString::from(format!("card-{}", task.id)))
        .flex_none()
        .relative()
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .bg(theme::panel_2())
        .p(px(12.))
        .cursor_pointer()
        .hover(|s| s.bg(theme::raised()).border_color(rgb_line_strong()))
        .child(
            div()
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
                        .child(agent_mark)
                        .child(format!("{}-{}", task.key_prefix(project), task.number)),
                )
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(8.))
                        .overflow_hidden()
                        .children(type_badges(task))
                        .children(badges), // G2.3/G2.4 hook
                )
                .child(
                    div()
                        .ml_auto()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.))
                        .text_color(state_color)
                        .children(state_icon)
                        .child(div().line_height(px(12.)).child(when)),
                ),
        )
        .child(
            text(13., 17.875)
                .text_color(
                    if task.status == Status::Done && task.resolution.as_deref() == Some("wont_fix")
                    {
                        theme::muted()
                    } else {
                        theme::fg()
                    },
                )
                .child(task.title.clone()),
        )
        .when_some(
            task.attention_reason
                .as_ref()
                .filter(|_| task.status == Status::NeedsAttention),
            |d, reason| {
                d.child(
                    div()
                        .mt(px(8.))
                        .rounded(px(6.))
                        .bg(alpha(theme::status(Status::NeedsAttention), 0.08))
                        .px(px(8.))
                        .py(px(6.))
                        .text_size(px(12.))
                        .line_height(px(16.5))
                        .text_color(alpha(theme::tw::amber_200(), 0.9))
                        .child(div().line_clamp(3).child(reason.clone())),
                )
            },
        )
        .when_some(task.todos.as_ref().filter(|t| !t.is_empty()), |d, todos| {
            d.child(card_todos(todos))
        })
}

fn rgb_line_strong() -> gpui::Rgba {
    gpui::rgb(0x33333f)
}

/// How many of its agent's todos a card lists; the rest are counted.
const CARD_TODOS: usize = 5;

/// The agent's todo list on a card (TaskCard.tsx's CardTodos).
fn card_todos(todos: &[crate::data::Todo]) -> impl IntoElement {
    let more = todos.len().saturating_sub(CARD_TODOS);
    div()
        .mt(px(8.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .text_size(px(12.))
        .line_height(px(16.5))
        .children(todos.iter().take(CARD_TODOS).enumerate().map(|(i, t)| {
            let (mark, color) = match t.status.as_str() {
                "completed" => ("✓", theme::faint()),
                "in_progress" => ("◐", theme::fg()),
                _ => ("○", theme::muted()),
            };
            div()
                .flex()
                .h(px(stacked_row(i, 16.5, 2.)))
                .gap(px(6.))
                .text_color(color)
                .when(t.status == "completed", |d| d.line_through())
                .child(div().flex_none().child(mark))
                .child(div().min_w_0().truncate().child(t.text.clone()))
        }))
        .when(more > 0, |d| {
            d.child(
                div()
                    .h(px(stacked_row(CARD_TODOS, 16.5, 2.)))
                    .text_color(theme::faint())
                    .child(format!(
                        "({more} more item{})",
                        if more == 1 { "" } else { "s" }
                    )),
            )
        })
}

/// The height of row `i` of a stack of rows `height` tall and `gap` apart, that keeps each where the web UI has it.
/// GPUI rounds every length to whole pixels before layout (a 16.5px row is 16), so a stack of them drifts from the
/// browser's, which places each at its fractional offset and draws its text on the nearest pixel: here the rows
/// alternate between the heights either side, each starting at its offset rounded.
fn stacked_row(i: usize, height: f32, gap: f32) -> f32 {
    let top = |i: usize| (i as f32 * (height + gap) + 0.5).floor();
    top(i + 1) - top(i) - gap
}
