//! The sidebar (layout/Sidebar.tsx and sidebar/): the name and the connection's dot, the active profile's assistant,
//! the profiles with their status bars, Analytics and the Guide, the plugins' pages, the starred tasks and those with a
//! reminder, the favourite projects, the projects by host with their groups (which fold) and hidden ones, the Update
//! button and Settings. In the narrow layout it is a drawer over the page.

mod assistant;
mod marked;
mod menus;
mod projects;
mod update;

use std::collections::HashSet;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Window, div, img, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::route::Route;
use huntaway_client::storage::{self, ACTIVE_PROFILE};
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::menu::ContextMenu;
use huntaway_widgets::status::status_bar;
use huntaway_widgets::theme::{self, tw, white};
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, Status as WStatus};

use crate::app::AppState;
use crate::model::{self, Marks, ProjectLists, SidebarStats};
use crate::parts::{Weight, icon, nav_item, nav_item_titled, profile_avatar, text};
use projects::Rows;

/// The sidebar's width beside the page (`w-60`).
pub const WIDTH: f32 = 240.;

pub struct Sidebar {
    app: Entity<AppState>,
    /// In the narrow layout's drawer, which it fills.
    drawer: bool,
    /// Hosts whose hidden projects are shown (for this session).
    show_hidden: HashSet<String>,
    menu: Option<Entity<ContextMenu>>,
    /// A project's dialog: archiving it, or naming a group.
    dialog: Option<gpui::AnyView>,
    /// The starred and reminded tasks' menu's dialog (a reminder's time, a title), and why its change failed.
    marked_dialog: Option<gpui::AnyView>,
    marked_err: Option<String>,
    /// Why the last change of a project's group failed.
    group_error: Option<String>,
    /// The Update button's restart dialog (server/RestartModal.tsx), while it's open.
    restart: Option<Entity<crate::restart::RestartDialog>>,
    _subscriptions: Vec<Subscription>,
    /// Draws it again as the reminders it lists come due (`useReminderClock`).
    _clock: gpui::Task<()>,
}

/// What a sidebar row needs to know of the page: its route, and the task open in a panel.
struct Here {
    route: Route,
    panel_task: Option<String>,
}

impl Sidebar {
    pub fn new(app: Entity<AppState>, drawer: bool, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe(&app, |_, _, cx| cx.notify())];
        Self {
            app,
            drawer,
            show_hidden: HashSet::new(),
            menu: None,
            dialog: None,
            group_error: None,
            marked_dialog: None,
            marked_err: None,
            restart: None,
            _subscriptions: subs,
            _clock: cx.spawn(async move |this, cx| {
                loop {
                    let timer = cx.background_executor().timer(Duration::from_secs(30));
                    timer.await;
                    let drawn = this.update(cx, |s, cx| {
                        let app = s.app.read(cx);
                        if app.fixed_now.is_none()
                            && !model::reminder_tasks(app.board.tasks.values()).is_empty()
                        {
                            cx.notify();
                        }
                    });
                    if drawn.is_err() {
                        return;
                    }
                }
            }),
        }
    }

    fn go(&self, route: Route, cx: &mut App) {
        self.app.update(cx, |a, cx| a.go(&route, cx));
    }

    fn marks(&self, cx: &App) -> Marks {
        let store = &self.app.read(cx).store;
        Marks {
            hidden: storage::hidden_projects().get(store).into_iter().collect(),
            pinned: storage::pinned_projects().get(store).into_iter().collect(),
            favorites: storage::favorite_projects()
                .get(store)
                .into_iter()
                .collect(),
        }
    }

    fn collapsed_groups(&self, cx: &App) -> HashSet<String> {
        storage::collapsed_groups()
            .get(&self.app.read(cx).store)
            .into_iter()
            .collect()
    }

    fn toggle_group(&mut self, key: String, cx: &mut Context<Self>) {
        let store = self.app.read(cx).store.clone();
        let mut keys = storage::collapsed_groups().get(&store);
        if let Some(i) = keys.iter().position(|k| *k == key) {
            keys.remove(i);
        } else {
            keys.push(key);
        }
        storage::collapsed_groups().set(&store, &keys);
        cx.notify();
    }

    fn toggle_section(&mut self, key: &str, cx: &mut Context<Self>) {
        let store = self.app.read(cx).store.clone();
        let mut keys = storage::collapsed_sections().get(&store);
        if let Some(i) = keys.iter().position(|k| k == key) {
            keys.remove(i);
        } else {
            keys.push(key.to_owned());
        }
        storage::collapsed_sections().set(&store, &keys);
        cx.notify();
    }
}

/// The active profile's tint and name, and the profile names, as the page has them.
fn active_profile(app: &AppState) -> Option<String> {
    huntaway_client::page::active_for(&app.board, &app.store, &app.route())
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = huntaway_widgets::narrow(window);
        let app = self.app.read(cx);
        let board = app.board.clone();
        let route = app.route();
        let here = Here {
            route: route.clone(),
            panel_task: app.router.panel().map(|p| p.task_id),
        };
        let connected = board.connected;
        let names = huntaway_client::page::profile_names(&board);
        let active = active_profile(app);
        if let Some(a) = &active
            && ACTIVE_PROFILE.get(&app.store).as_deref() != Some(a.as_str())
        {
            ACTIVE_PROFILE.set(&app.store, Some(a));
        }
        let plugins: Vec<_> = app
            .plugins
            .iter()
            .filter(|p| p.nav.is_some() && p.error.is_none())
            .cloned()
            .collect();
        let route_task = match &route {
            Route::Task { task_id } => board.tasks.get(task_id).cloned(),
            _ => None,
        };
        let active_project: Option<String> = match &route {
            Route::Board { project_id }
            | Route::ProjectSettings { project_id, .. }
            | Route::Images { project_id }
            | Route::Learn { project_id, .. } => Some(project_id.clone()),
            _ => route_task.and_then(|t| t.project_id.clone()),
        };
        let app_entity = self.app.clone();
        let marks = self.marks(cx);
        let rows = Rows {
            stats: SidebarStats::new(&board),
            lists: ProjectLists::new(&board, active.as_deref(), &marks),
            marks,
            active: active.clone(),
            project: active_project,
            route: route.clone(),
            narrow,
        };

        // The header: the name, the connection's dot, and in the drawer its close button.
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(48.))
            .px(px(16.))
            .gap(px(8.))
            .when(!self.drawer, |d| {
                d.child(window_controls::space(window_controls::Side::Left, 16.))
            })
            .child(img("logo.svg").size(px(20.)).flex_none())
            .child(
                text(13.5, 20.25)
                    .semibold()
                    .child(huntaway_a11y::text("Huntaway")),
            )
            .child(
                div()
                    .id("connection")
                    .ml_auto()
                    .size(px(6.))
                    .rounded_full()
                    .bg(if connected {
                        tw::emerald_400()
                    } else {
                        tw::red_400()
                    })
                    .tooltip(huntaway_widgets::tooltip::text(if connected {
                        "Connected"
                    } else {
                        "Reconnecting…"
                    })),
            )
            .when(self.drawer, |d| {
                let app = app_entity.clone();
                d.child(
                    div().mr(px(-8.)).child(
                        IconButton::new("close-menu", Icon::X, 18.)
                            .title("Close the menu")
                            .on_click(move |_, _, cx| {
                                app.update(cx, |a, cx| {
                                    a.drawer_open = false;
                                    cx.notify();
                                })
                            }),
                    ),
                )
            })
            .child(window_controls::bar());

        let assistant = active
            .as_ref()
            .and_then(|name| self.assistant_entry(name, &route, narrow, cx));

        // The profiles, Analytics and the Guide (`ProfileNav`).
        let several = names.len() > 1;
        let profiles = div()
            .child(huntaway_a11y::open(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Navigation).name("Profiles"),
            ))
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(2.))
            .px(px(8.))
            .children(names.iter().map(|name| {
                let by = rows.stats.by_profile.get(name).cloned().unwrap_or_default();
                let bar = status_bar(|s| {
                    let p = match s {
                        WStatus::InProgress => huntaway_protocol::domain::Status::InProgress,
                        WStatus::NeedsAttention => {
                            huntaway_protocol::domain::Status::NeedsAttention
                        }
                        WStatus::InReview => huntaway_protocol::domain::Status::InReview,
                        WStatus::ReadyForMerge => huntaway_protocol::domain::Status::ReadyForMerge,
                        _ => return 0,
                    };
                    by.get(&p).copied().unwrap_or(0)
                });
                let current = several && Some(name) == active.as_ref();
                let (n, menu_name, pressed_name) = (name.clone(), name.clone(), name.clone());
                let this = cx.entity();
                let title = if current {
                    format!("All of {name}'s tasks. The sidebar lists {name}'s projects")
                } else if several {
                    format!("Switch to {name}, back on the page you were on there last")
                } else {
                    format!("All of {name}'s tasks")
                };
                nav_item_titled(
                    SharedString::from(format!("profile-{name}")),
                    profile_avatar(name, several && Some(name) != active.as_ref(), 18., 10.),
                    name.clone(),
                    matches!(&route, Route::Profile { profile } if profile == name),
                    current,
                    narrow,
                    bar.map(IntoElement::into_any_element),
                    Some(title),
                    None,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    let n = n.clone();
                    s.app.update(cx, |a, cx| a.switch_profile(&n, cx))
                }))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |s, e: &gpui::MouseDownEvent, window, cx| {
                        s.profile_menu(&menu_name, e.position, window, cx)
                    }),
                )
                .child(crate::parts::Places::long_press(move |at, window, cx| {
                    this.update(cx, |s, cx| s.profile_menu(&pressed_name, at, window, cx))
                }))
            }))
            .child(
                nav_item(
                    "analytics",
                    icon("chart-column", 15., theme::muted()),
                    "Analytics",
                    matches!(route, Route::Analytics { .. }),
                    false,
                    narrow,
                    None,
                )
                .on_click(cx.listener(|s, _, _, cx| s.go(Route::Analytics { profile: None }, cx))),
            )
            .child(
                nav_item_titled(
                    "guide",
                    icon("circle-question-mark", 15., theme::muted()),
                    "Guide",
                    matches!(route, Route::Guide { .. }),
                    false,
                    narrow,
                    None,
                    Some("How the board works".into()),
                    None,
                )
                .on_click(cx.listener(|s, _, _, cx| s.go(Route::Guide { page: None }, cx))),
            )
            .child(huntaway_a11y::close());

        // The plugins' pages (`PluginEntries`); none leaves no gap.
        // HE-130: the profile's Learn page, while the `learning` experiment is on (`LearnEntry`).
        let learn_row = active
            .clone()
            .filter(|_| crate::learning::learning_on(&self.app.read(cx).board))
            .map(|profile| {
                let open =
                    matches!(&route, Route::ProfileLearn { profile: p, .. } if *p == profile);
                nav_item(
                    "learn",
                    icon("graduation-cap", 15., theme::muted()),
                    "Learn",
                    open,
                    false,
                    narrow,
                    None,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.go(
                        Route::ProfileLearn {
                            profile: profile.clone(),
                            subject: None,
                            guide: None,
                        },
                        cx,
                    )
                }))
            });
        let plugin_rows = (!plugins.is_empty() || learn_row.is_some()).then(|| {
            div()
                .relative()
                .child(huntaway_a11y::open(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Navigation).name("Plugins"),
                ))
                .flex()
                .flex_col()
                .gap(px(2.))
                .pb(px(12.))
                .children(plugins.iter().map(|p| {
                    let id = p.id.clone();
                    nav_item(
                        SharedString::from(format!("plugin-{}", p.id)),
                        icon("blocks", 15., theme::muted()),
                        p.nav.as_ref().map_or(p.name.clone(), |n| n.title.clone()),
                        matches!(&route, Route::Plugin { plugin, .. } if *plugin == p.id),
                        false,
                        narrow,
                        None,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.go(
                            Route::Plugin {
                                plugin: id.clone(),
                                path: String::new(),
                            },
                            cx,
                        )
                    }))
                }))
                .children(learn_row)
        });

        let marked = self.marked_tasks(&here, narrow, cx);

        // The favourites.
        let favorites = (!rows.lists.favorites.is_empty()).then(|| {
            let favorites: Vec<AnyElement> = rows
                .lists
                .favorites
                .iter()
                .map(|p| self.project_row(p, false, &rows, cx))
                .collect();
            div()
                .pb(px(12.))
                .child(
                    div()
                        .flex()
                        .h(px(24.))
                        .items_center()
                        .gap(px(6.))
                        .px(px(8.))
                        .pb(px(4.))
                        .text_size(px(11.))
                        .semibold()
                        .text_color(theme::faint())
                        .child(icon("star", 11., theme::faint()))
                        .child("FAVORITES".a11y(huntaway_a11y::text_node("Favorites"))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .children(favorites)
                        .a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Group).name("Favorites"),
                        ),
                )
        });

        let project_rows = self.projects(&rows, cx);
        let update = self.update_button(cx);
        let restarting = board.restart.is_some();

        let projects_heading = div()
            .flex()
            .items_center()
            .px(px(8.))
            .pb(px(4.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .flex()
                    .text_size(px(11.))
                    .line_height(px(16.5))
                    .semibold()
                    .text_color(theme::faint())
                    .child("PROJECTS")
                    .when_some(active.clone().filter(|_| several), |d, a| {
                        d.child(
                            div()
                                .id("projects-of")
                                .flex()
                                .flex_none()
                                .font_weight(gpui::FontWeight::NORMAL)
                                .tooltip(huntaway_widgets::tooltip::text(format!(
                                    "{a}'s projects, and the pinned ones"
                                )))
                                .child(" · ")
                                .child(div().text_color(theme::accent()).child(a)),
                        )
                    })
                    .a11y(huntaway_a11y::text_node(
                        match active.clone().filter(|_| several) {
                            Some(a) => format!("Projects · {a}"),
                            None => "Projects".into(),
                        },
                    )),
            )
            .child(
                // New project's dialog (NewProjectModal.tsx), in the active profile to start with.
                div()
                    .id("add-project")
                    .on_click({
                        let app = self.app.clone();
                        move |_, window, cx| {
                            let profile = active_profile(app.read(cx));
                            crate::new_project::open(&app, profile, window, cx);
                        }
                    })
                    .ml_auto()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(white(0.05)))
                    .tooltip(huntaway_widgets::tooltip::text("Add project"))
                    .child(icon("plus", 14., theme::muted()))
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                            .name("Add project")
                            .title("Add project"),
                    ),
            );

        let menu = self.menu.clone();
        div()
            .child(huntaway_a11y::open(huntaway_a11y::Node::new(
                huntaway_a11y::Role::Complementary,
            )))
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .when(self.drawer, |d| d.w_full())
            .when(!self.drawer, |d| d.w(px(WIDTH)))
            .border_r_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .child(header)
            .children(assistant)
            .child(profiles)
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
                    .children(plugin_rows)
                    .children(marked)
                    .children(favorites)
                    .child(projects_heading)
                    .child(div().flex().flex_col().gap(px(2.)).children(project_rows)),
            )
            .child(
                window.use_keyed_state(("usage-panel", self.drawer as usize), cx, |_, cx| {
                    crate::analytics::usage::UsagePanel::new(self.app.clone(), None, cx)
                }),
            )
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(theme::line())
                    .p(px(8.))
                    .children(update)
                    .children(crate::notices::reload_button(restarting, cx))
                    .children(self.restart.clone())
                    .child(
                        nav_item(
                            "settings",
                            icon("settings", 15., theme::muted()),
                            "Settings",
                            matches!(route, Route::Settings { .. }),
                            false,
                            narrow,
                            None,
                        )
                        .on_click(
                            cx.listener(|s, _, _, cx| s.go(Route::Settings { tab: None }, cx)),
                        ),
                    ),
            )
            .child(huntaway_a11y::close())
            .children(
                menu.as_ref()
                    .map(|m| ContextMenu::overlay(m, cx).into_any_element()),
            )
            .children(self.dialog.clone())
            .children(self.marked_dialog.clone())
    }
}
