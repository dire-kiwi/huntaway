//! The sidebar's projects (sidebar/HostProjects.tsx, ProjectGroup.tsx and ProjectRow.tsx): by host, with their groups,
//! which fold, the hidden ones, and the groups only group tasks are left in.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::route::Route;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::status::running_dot;
use huntaway_widgets::theme::{self, tw, white};

use super::Sidebar;
use crate::model::{self, Entry, HProject, Marks, ProjectLists, SidebarStats, Stats, hidden_key};
use crate::parts::{Places, Weight, counts, icon, nav_item_titled, profile_avatar};

/// What every project's row is drawn from, besides its project (`RowProps`).
pub(super) struct Rows {
    pub stats: SidebarStats,
    pub marks: Marks,
    pub lists: ProjectLists,
    /// The profile whose projects the sidebar lists.
    pub active: Option<String>,
    /// The project whose page is open.
    pub project: Option<String>,
    pub route: Route,
    pub narrow: bool,
}

impl Rows {
    fn is_open(&self, p: &HProject) -> bool {
        self.project.as_deref() == Some(p.id.as_str())
    }
}

impl Sidebar {
    /// A project's row (`ProjectRow`). `dim`: one that's hidden, listed under its host's hidden row.
    pub(super) fn project_row(
        &self,
        p: &HProject,
        dim: bool,
        rows: &Rows,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Rows {
            stats,
            marks,
            narrow,
            ..
        } = rows;
        let (narrow, active) = (*narrow, rows.active.as_deref());
        let s = stats.of(&p.id);
        let board = &self.app.read(cx).board;
        let owner = model::profile_of(board, &p.host_id, &p.profile_id);
        let pin = marks.is_pinned(p);
        let right = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .when(s.running > 0, |d| d.child(running_dot()))
            .children(counts(s.attention, s.ready))
            .when(pin, |d| {
                d.child(
                    icon("pin", 11., theme::faint())
                        .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Image).name("Pinned")),
                )
            })
            .when_some(
                owner.clone().filter(|o| pin && Some(o.as_str()) != active),
                |d, o| d.child(profile_avatar(&o, true, 16., 9.)),
            );
        let mut notes: Vec<String> = vec![];
        if rows.lists.grouped && marks.is_favorite(p) {
            let host = board.hosts.iter().find(|h| *h.id == *p.host_id);
            notes.push(format!("On {}", host.map_or(&*p.host_id, |h| &h.name)));
        }
        if dim {
            notes.push(format!(
                "{} is hidden from the sidebar; right-click it to show it again",
                p.name
            ));
        }
        if pin {
            notes.push(match owner.as_deref() {
                Some(o) if Some(o) != active => {
                    format!("In {o}, pinned to every profile's sidebar")
                }
                _ => "Pinned to every profile's sidebar".into(),
            });
        }
        let title = (!notes.is_empty()).then(|| notes.join("\n"));
        let id = p.id.clone();
        let (menu_p, pressed_p) = (p.clone(), p.clone());
        let this = cx.entity();
        // HE-130: its Learn page, while the `learning` experiment is on and its own host has it: shown on hover, while
        // it's open, and always on a phone.
        let learning =
            crate::learning::learning_on(board) && crate::learning::host_learns(board, &p.host_id);
        let learn_open = matches!(
            self.app.read(cx).router.route(),
            Route::Learn { project_id, .. } if project_id == p.id
        );
        let group = SharedString::from(format!("project-row-{}-{}", p.host_id, p.id));
        let learn = learning.then(|| {
            let id = p.id.clone();
            let node = huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                .name(format!("Learn {}", p.name))
                .title(format!("Learn: {}'s subjects", p.name));
            let tip = format!("Learn: {}'s subjects", p.name);
            div()
                .id(SharedString::from(format!("learn-{}-{}", p.host_id, p.id)))
                .ml(px(2.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(px(if narrow { 40. } else { 32. }))
                .w(px(28.))
                .rounded(px(6.))
                .cursor_pointer()
                .map(|d| {
                    if learn_open {
                        d.bg(theme::raised())
                    } else if narrow {
                        d.hover(|s| s.bg(white(0.04)))
                    } else {
                        d.opacity(0.)
                            .group_hover(group.clone(), |s| s.opacity(1.))
                            .hover(|s| s.bg(white(0.04)))
                    }
                })
                .child(icon(
                    "graduation-cap",
                    14.,
                    if learn_open {
                        theme::accent()
                    } else {
                        theme::faint()
                    },
                ))
                .tooltip(huntaway_widgets::tooltip::text(tip))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.go(
                        Route::Learn {
                            project_id: id.clone(),
                            subject: None,
                            guide: None,
                        },
                        cx,
                    )
                }))
                .a11y(if learn_open {
                    node.attr("aria-current", "true")
                } else {
                    node
                })
        });
        let row = nav_item_titled(
            SharedString::from(format!("project-{}-{}", p.host_id, p.id)),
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
                .child(huntaway_a11y::text(
                    p.key.chars().take(3).collect::<String>(),
                )),
            p.name.clone(),
            rows.is_open(p) && !learn_open,
            false,
            narrow,
            Some(right.into_any_element()),
            title,
            None,
        )
        .min_w_0()
        .flex_1()
        .when(dim, |d| d.opacity(0.6))
        .on_click(cx.listener(move |s, _, _, cx| {
            s.go(
                Route::Board {
                    project_id: id.clone(),
                },
                cx,
            )
        }))
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(move |s, e: &gpui::MouseDownEvent, window, cx| {
                s.project_menu(&menu_p, e.position, window, cx)
            }),
        )
        .child(Places::long_press(move |at, window, cx| {
            this.update(cx, |s, cx| s.project_menu(&pressed_p, at, window, cx))
        }));
        div()
            .group(group.clone())
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .child(row)
            .children(learn)
            .into_any_element()
    }

    /// The projects by host, their groups and hidden ones (`HostProjects`).
    pub(super) fn projects(&self, rows: &Rows, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Rows {
            stats,
            marks,
            lists,
            route,
            narrow,
            ..
        } = rows;
        let (narrow, active) = (*narrow, &rows.active);
        let board = self.app.read(cx).board.clone();
        let mut project_rows: Vec<AnyElement> = vec![];
        for g in &lists.groups {
            let mut host_rows: Vec<AnyElement> = vec![];
            if lists.grouped {
                let host_id = g.host.id.clone();
                host_rows.push(
                    div()
                        .id(SharedString::from(format!("host-{}", g.host.id)))
                        .flex()
                        .w_full()
                        .items_center()
                        .gap(px(6.))
                        .px(px(10.))
                        .pt(px(4.))
                        .pb(px(2.))
                        .cursor_pointer()
                        .text_size(px(10.5))
                        .text_color(theme::faint())
                        .hover(|s| s.text_color(theme::muted()))
                        .child(div().size(px(6.)).rounded_full().bg(if g.host.connected {
                            theme::alpha(tw::emerald_400(), 0.7)
                        } else {
                            tw::red_400().into()
                        }))
                        .child(huntaway_a11y::text(format!(
                            "{}{}",
                            g.host.name,
                            if g.host.connected {
                                ""
                            } else if g.host.status.as_deref() == Some("needs_update") {
                                " · needs update"
                            } else {
                                " · offline"
                            }
                        )))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.go(
                                Route::Host {
                                    host_id: host_id.clone(),
                                },
                                cx,
                            )
                        }))
                        .a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                .title(format!("Configure {}", g.host.name)),
                        )
                        .into_any_element(),
                );
            }
            for e in &g.entries {
                match e {
                    Entry::Project(p) => host_rows.push(
                        div()
                            .flex()
                            .child(self.project_row(p, false, rows, cx))
                            .into_any_element(),
                    ),
                    Entry::Group {
                        name,
                        host_id,
                        projects,
                    } => host_rows.extend(self.group(host_id, name, projects, rows, cx)),
                }
            }
            // The host's hidden projects (`HiddenProjects`).
            let off: Vec<&HProject> = g
                .projects
                .iter()
                .filter(|p| marks.hidden.contains(&hidden_key(p)))
                .collect();
            if !off.is_empty() {
                let open = self.show_hidden.contains(&*g.host.id);
                let total = off
                    .iter()
                    .map(|p| stats.of(&p.id))
                    .fold(Stats::default(), |a, b| a + b);
                let host_id = g.host.id.to_string();
                host_rows.push(
                    nav_item_titled(
                        SharedString::from(format!("hidden-{}", g.host.id)),
                        icon("eye-off", 14., theme::faint()),
                        format!("{} hidden", off.len()),
                        !open && off.iter().any(|p| rows.is_open(p)),
                        false,
                        narrow,
                        Some(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .when(!open && total.running > 0, |d| d.child(running_dot()))
                                .when(!open, |d| d.children(counts(total.attention, total.ready)))
                                .child(icon(
                                    if open {
                                        "chevron-down"
                                    } else {
                                        "chevron-right"
                                    },
                                    13.,
                                    theme::faint(),
                                ))
                                .into_any_element(),
                        ),
                        Some(
                            if open {
                                "Leave hidden projects out"
                            } else {
                                "Show hidden projects"
                            }
                            .into(),
                        ),
                        Some(open),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.show_hidden.remove(&host_id) {
                            s.show_hidden.insert(host_id.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
                );
                if open {
                    let inner: Vec<AnyElement> = off
                        .iter()
                        .map(|p| {
                            div()
                                .flex()
                                .child(self.project_row(p, true, rows, cx))
                                .into_any_element()
                        })
                        .collect();
                    host_rows.push(
                        div()
                            .ml(px(12.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .border_l_1()
                            .border_color(theme::line())
                            .pl(px(4.))
                            .children(inner)
                            .into_any_element(),
                    );
                }
            }
            // Groups with only group tasks left (`orphans`).
            for name in &g.orphans {
                let key = model::group_key(&g.host.id, name);
                let s = stats.of(&format!("g:{key}"));
                let (h, n) = (g.host.id.to_string(), name.clone());
                let elsewhere = board
                    .projects
                    .iter()
                    .any(|p| *p.host_id == *g.host.id && p.group_name.as_deref() == Some(name));
                let title = if elsewhere {
                    format!(
                        "{name}'s projects are in other profiles; {}'s group tasks in it are here",
                        active.as_deref().unwrap_or_default()
                    )
                } else {
                    format!("{name} has no projects any more; its group tasks are still here")
                };
                host_rows.push(
                    nav_item_titled(
                        SharedString::from(format!("orphan-{key}")),
                        icon("folder", 14., theme::faint()),
                        div().italic().child(huntaway_a11y::text(name.to_string())),
                        matches!(&route, Route::Group { host_id, group } if *host_id == h && group == name),
                        false,
                        narrow,
                        Some(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .when(s.running > 0, |d| d.child(running_dot()))
                                .children(counts(s.attention, s.ready))
                                .into_any_element(),
                        ),
                        Some(title),
                        None,
                    )
                    .on_click(cx.listener(move |sb, _, _, cx| {
                        sb.go(
                            Route::Group {
                                host_id: h.clone(),
                                group: n.clone(),
                            },
                            cx,
                        )
                    }))
                    .into_any_element(),
                );
            }
            project_rows.push(
                div()
                    .flex()
                    .flex_col()
                    .when(lists.grouped, |d| d.pb(px(8.)))
                    .children(host_rows)
                    .into_any_element(),
            );
        }
        if let Some(err) = self.group_error.clone() {
            project_rows.push(
                div()
                    .flex()
                    .items_start()
                    .gap(px(4.))
                    .px(px(10.))
                    .py(px(4.))
                    .text_size(px(11.5))
                    .text_color(tw::red_400())
                    .child(div().flex_1().min_w_0().child(huntaway_a11y::text(err)))
                    .child(
                        IconButton::new("group-error", Icon::X, 12.)
                            .title("Dismiss")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.group_error = None;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        if lists.shown.is_empty() {
            project_rows.push(
                div()
                    .w_full()
                    .rounded(px(6.))
                    .border_1()
                    .border_dashed()
                    .border_color(theme::line())
                    .px(px(12.))
                    .py(px(12.))
                    .text_center()
                    .text_size(px(12.))
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(if board.projects.is_empty() {
                        "No projects yet".to_string()
                    } else {
                        format!(
                            "No projects in {} yet",
                            active.as_deref().unwrap_or("this profile")
                        )
                    }))
                    .into_any_element(),
            );
        }
        project_rows
    }

    /// A group's row, which opens its board, and its projects under it unless it's collapsed (`ProjectGroup`).
    fn group(
        &self,
        host_id: &str,
        name: &str,
        projects: &[HProject],
        rows: &Rows,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Rows {
            stats,
            route,
            narrow,
            ..
        } = rows;
        let narrow = *narrow;
        let mut host_rows = vec![];
        let collapsed = self.collapsed_groups(cx);
        let key = model::group_key(host_id, name);
        let open = !collapsed.contains(&key);
        let empty = projects.is_empty();
        let total = projects
            .iter()
            .map(|p| stats.of(&p.id))
            .fold(stats.of(&format!("g:{key}")), |a, b| a + b);
        let on_group =
            matches!(&route, Route::Group { host_id: h, group } if h == host_id && group == name);
        let hides_active = !open && projects.iter().any(|p| rows.is_open(p));
        let lit = on_group || hides_active;
        let (k1, h1, n1) = (key.clone(), host_id.to_string(), name.to_string());
        let this = cx.entity();
        let menu = {
            let (host, name, listed) = (h1.clone(), n1.clone(), projects.to_vec());
            std::rc::Rc::new(
                move |at: gpui::Point<gpui::Pixels>,
                      window: &mut gpui::Window,
                      cx: &mut gpui::App| {
                    let (host, name, listed) = (host.clone(), name.clone(), listed.clone());
                    this.update(cx, |s, cx| s.group_menu(name, host, listed, at, window, cx))
                },
            )
        };
        let pressed = menu.clone();
        let row = div()
            .id(SharedString::from(format!("group-row-{key}")))
            .relative()
            .on_mouse_down(gpui::MouseButton::Right, move |e, window, cx| {
                menu(e.position, window, cx)
            })
            .flex()
            .h(px(if narrow { 40. } else { 32. }))
            .items_center()
            .rounded(px(6.))
            .text_size(px(13.))
            .text_color(if lit { theme::fg() } else { theme::muted() })
            .when(lit, |d| d.bg(theme::raised()))
            .child(if empty {
                div()
                    .w(px(if narrow { 32. } else { 24. }))
                    .flex_none()
                    .into_any_element()
            } else {
                div()
                    .id(SharedString::from(format!("fold-{key}")))
                    .child(huntaway_a11y::open(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                            .name(format!(
                                "{} {name}",
                                if open { "Collapse" } else { "Expand" }
                            ))
                            .title(if open { "Collapse" } else { "Expand" })
                            .expanded(open),
                    ))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .h_full()
                    .w(px(if narrow { 32. } else { 24. }))
                    .cursor_pointer()
                    .child(icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        13.,
                        theme::faint(),
                    ))
                    .on_click(cx.listener(move |s, _, _, cx| s.toggle_group(k1.clone(), cx)))
                    .into_any_element()
            })
            .child(
                div()
                    .id(SharedString::from(format!("group-{key}")))
                    .child(huntaway_a11y::open(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                            .title(format!("All of {name}'s tasks")),
                    ))
                    .tooltip(huntaway_widgets::tooltip::text(format!(
                        "All of {name}'s tasks"
                    )))
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(8.))
                    .pr(px(10.))
                    .cursor_pointer()
                    .when(!lit, |d| d.hover(|s| s.text_color(theme::fg())))
                    .child(icon("folder", 14., theme::muted()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(huntaway_a11y::text(name.to_string())),
                    )
                    .when(!open || empty, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .when(total.running > 0, |d| d.child(running_dot()))
                                .children(counts(total.attention, total.ready)),
                        )
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.go(
                            Route::Group {
                                host_id: h1.clone(),
                                group: n1.clone(),
                            },
                            cx,
                        )
                    })),
            )
            // Over its buttons, whose tooltips a long press would show.
            .child(Places::long_press(move |at, window, cx| {
                pressed(at, window, cx)
            }));
        host_rows.push(row.into_any_element());
        if open && !empty {
            let inner: Vec<AnyElement> = projects
                .iter()
                .map(|p| {
                    div()
                        .flex()
                        .child(self.project_row(p, false, rows, cx))
                        .into_any_element()
                })
                .collect();
            host_rows.push(
                div()
                    .ml(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .border_l_1()
                    .border_color(theme::line())
                    .pl(px(4.))
                    .children(inner)
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Group).name(name.to_string()),
                    )
                    .into_any_element(),
            );
        }
        host_rows
    }
}
