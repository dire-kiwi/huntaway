//! A board's header (Board.tsx): its name and what's on it, the board's controls, a project's settings and New task; and a
//! group's note while it has no projects left.

use gpui::{
    AnyElement, App, Context, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::route::Route;
use huntaway_protocol::domain::Status;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::{focus, tooltip, window_controls};

use super::{TaskBoard, toolbar};
use crate::model::{BoardKind, BoardTasks};
use crate::parts::{Weight, icon, profile_avatar, text};

impl TaskBoard {
    pub(super) fn header(
        &self,
        tasks: &BoardTasks,
        controls: Vec<AnyElement>,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let app = self.app.read(cx);
        let board = &app.board;
        let many_hosts = board.hosts.len() > 1;
        let (lead, name, note): (Option<AnyElement>, String, AnyElement) = match &self.kind {
            BoardKind::Profile { name, .. } => {
                let hosts = if many_hosts {
                    let on: Vec<String> = board
                        .hosts
                        .iter()
                        .filter(|h| {
                            board
                                .profiles
                                .iter()
                                .any(|p| p.host_id == h.id.as_str().into() && &p.name == name)
                        })
                        .map(|h| h.name.clone())
                        .collect();
                    format!("{} · ", on.join(", "))
                } else {
                    String::new()
                };
                let n = tasks.projects.len();
                (
                    Some(profile_avatar(name, false, 18., 10.).into_any_element()),
                    name.clone(),
                    text(11.5, 17.25)
                        .min_w_0()
                        .truncate()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(if n == 0 {
                            format!("{hosts}No projects yet")
                        } else {
                            format!("{hosts}{n} project{}", if n == 1 { "" } else { "s" })
                        }))
                        .into_any_element(),
                )
            }
            BoardKind::Project { .. } => {
                let p = tasks.projects.first();
                (
                    (!narrow).then(|| icon("folder-git-2", 16., theme::muted()).into_any_element()),
                    p.map_or_else(String::new, |p| p.name.clone()),
                    text(11.5, 17.25)
                        .min_w_0()
                        .truncate()
                        .font_family(theme::MONO)
                        .text_color(theme::faint())
                        .child(p.map_or_else(String::new, |p| p.repo_path.clone()))
                        .into_any_element(),
                )
            }
            BoardKind::Group { name, host_id } => {
                let host = board.hosts.iter().find(|h| h.id == *host_id);
                (
                    (!narrow).then(|| icon("folder", 16., theme::muted()).into_any_element()),
                    name.clone(),
                    self.group_projects(tasks, host.filter(|_| many_hosts).map(|h| &*h.name))
                        .into_any_element(),
                )
            }
        };
        let app_entity = self.app.clone();
        let project_settings = match &self.kind {
            BoardKind::Project { project_id, .. } => Some(project_id.clone()),
            _ => None,
        };
        // HE-148
        let images = tasks
            .projects
            .first()
            .filter(|_| project_settings.is_some())
            .filter(|p| board.host_has(&p.host_id, crate::images::CAPABILITY))
            .map(|p| crate::images::gallery_button(&self.app, &p.id));
        let can_add = self.can_add(tasks, cx);
        div()
            .child(huntaway_a11y::open(huntaway_a11y::Node::new(
                huntaway_a11y::Role::Banner,
            )))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(if narrow { 8. } else { 12. }))
            .h(px(48.))
            .px(px(if narrow { 12. } else { 20. }))
            .border_b_1()
            .border_color(theme::line())
            .when(narrow, |d| {
                let app = app_entity.clone();
                d.child(
                    div().ml(px(-6.)).flex_none().child(
                        IconButton::new("menu-button", Icon::Menu, 18.)
                            .title("Menu")
                            .on_click(move |_, _, cx| {
                                app.update(cx, |a, cx| {
                                    a.drawer_open = true;
                                    cx.notify();
                                })
                            }),
                    ),
                )
            })
            .children(lead)
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(8.))
                    .child(
                        text(14., 21.)
                            .flex_none()
                            .when(narrow, |d| d.flex_shrink(1.).min_w_0().truncate())
                            .semibold()
                            .child(name.clone())
                            .a11y(
                                huntaway_a11y::Node::new(huntaway_a11y::Role::Heading(1))
                                    .text(name),
                            ),
                    )
                    .when(!narrow, |d| d.child(note)),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(window_controls::no_drag())
                    .children(controls)
                    .children(images)
                    .when_some(project_settings, |d, id| {
                        let app = app_entity.clone();
                        d.child(
                            IconButton::new("project-settings", Icon::Settings2, 15.)
                                .title("Project settings")
                                .on_click(move |_, _, cx| {
                                    app.update(cx, |a, cx| {
                                        a.go(
                                            &huntaway_client::route::Route::ProjectSettings {
                                                project_id: id.clone(),
                                                tab: None,
                                            },
                                            cx,
                                        )
                                    })
                                }),
                        )
                    })
                    .when(can_add, |d| {
                        d.child(new_task_button(narrow, window).on_click(
                            cx.listener(|b, _, window, cx| b.new_task_in(Status::Todo, window, cx)),
                        ))
                    }),
            )
            .children(window_controls::bar_end(20.))
    }

    /// Whether tasks can be made on the board: in its projects, or on a profile's, scratch tasks, where a host of the
    /// profile runs agents (`scratchHost`).
    pub fn can_add(&self, tasks: &BoardTasks, cx: &App) -> bool {
        !tasks.projects.is_empty()
            || matches!(&self.kind, BoardKind::Profile { name, .. }
                if crate::new_task::scratch_profile(&self.app.read(cx).board, name).is_some())
    }

    /// A group's projects, each of which opens its own board, after its host's name where there are several.
    fn group_projects(&self, tasks: &BoardTasks, host: Option<&str>) -> impl IntoElement {
        let last = tasks.projects.len().saturating_sub(1);
        text(11.5, 17.25)
            .flex()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_color(theme::faint())
            .when_some(host, |d, name| {
                d.child(
                    div()
                        .flex_none()
                        .mr(px(6.))
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(format!("{name} ·"))),
                )
            })
            .children(tasks.projects.iter().enumerate().map(|(i, p)| {
                let title = format!("Open the {} board", p.name);
                let (app, to) = (
                    self.app.clone(),
                    Route::Board {
                        project_id: p.id.clone(),
                    },
                );
                let button = div()
                    .id(SharedString::from(format!("group-project-{}", p.id)))
                    .child(huntaway_a11y::open(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button).title(title.clone()),
                    ))
                    .child(window_controls::no_drag())
                    .map(focus::button)
                    .min_w_0()
                    .truncate()
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme::fg()))
                    .tooltip(tooltip::text(title))
                    .on_click(move |_, _, cx| app.update(cx, |a, cx| a.go(&to, cx)))
                    .child(huntaway_a11y::text(p.name.clone()));
                div()
                    .flex()
                    .map(|d| {
                        if i == last {
                            d.min_w_0()
                        } else {
                            d.flex_none()
                        }
                    })
                    .child(button)
                    .when(i < last, |d| d.child(div().mr(px(3.)).child(",")))
            }))
    }

    /// Under a group's header, while only its group tasks are left.
    pub(super) fn notice(&self, tasks: &BoardTasks, narrow: bool) -> Option<impl IntoElement> {
        let BoardKind::Group { name, .. } = &self.kind else {
            return None;
        };
        tasks.projects.is_empty().then(|| {
            div()
                .flex_none()
                .border_b_1()
                .border_color(theme::line())
                .bg(alpha(theme::panel(), 0.6))
                .px(px(if narrow { 12. } else { 20. }))
                .py(px(8.))
                .text_size(px(12.5))
                .line_height(px(18.75))
                .text_color(theme::muted())
                .child(huntaway_a11y::text(format!(
                    "{name} has no projects any more, so only its group tasks are left. Their agents can still run, and you can delete them; put a project back in the group to plan in it again."
                )))
        })
    }
}

/// A board's New task button (`NewTaskButton`): just its + in the narrow layout.
fn new_task_button(narrow: bool, window: &Window) -> gpui::Stateful<gpui::Div> {
    div()
        .child(huntaway_a11y::open(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Button).name("New task"),
        ))
        .id("new-task")
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(if narrow { 36. } else { 28. }))
        .when(narrow, |d| d.w(px(36.)))
        .when(!narrow, |d| d.px(px(10.)))
        .rounded(px(6.))
        .bg(theme::accent_strong())
        .hover(|s| s.bg(theme::accent()))
        .cursor_pointer()
        .text_color(gpui::white())
        .text_size(px(12.))
        .line_height(px(16.))
        .child(icon("plus", 14., gpui::white()))
        .when(!narrow, |d| d.child(toolbar::label(window, "New task")))
}
