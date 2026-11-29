//! The sidebar (layout/Sidebar.tsx and sidebar/): the name and the connection's dot, the active profile's assistant,
//! the profiles with their status bars, Analytics and the Guide, the plugins' pages, the starred tasks and those with a
//! reminder, the favourite projects, the projects by host with their groups (which fold) and hidden ones, the Update
//! button and Settings. In the narrow layout it is a drawer over the page.

use std::collections::HashSet;

use gpui::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement, Pixels, Point, Render,
    SharedString, Styled, Subscription, Window, div, img, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::route::Route;
use huntaway_client::storage::{self, ACTIVE_PROFILE};
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::menu::{ContextMenu, MenuClosed, MenuItem};
use huntaway_widgets::status::{running_dot, status_bar};
use huntaway_widgets::theme::{self, tw, white};
use huntaway_widgets::{Icon, Status as WStatus};

use crate::app::AppState;
use crate::model::{self, Entry, HProject, Marks, ProjectLists, SidebarStats, Stats, hidden_key};
use crate::parts::{Weight, counts, icon, nav_item, profile_avatar, star_filled, text};

/// The sidebar's width beside the page (`w-60`).
pub const WIDTH: f32 = 240.;

pub struct Sidebar {
    app: Entity<AppState>,
    /// In the narrow layout's drawer, which it fills.
    drawer: bool,
    /// Hosts whose hidden projects are shown (for this session).
    show_hidden: HashSet<String>,
    menu: Option<Entity<ContextMenu>>,
    /// The starred and reminded tasks' menu's dialog (a reminder's time, a title), and why its change failed.
    marked_dialog: Option<gpui::AnyView>,
    marked_err: Option<String>,
    _subscriptions: Vec<Subscription>,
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
            marked_dialog: None,
            marked_err: None,
            _subscriptions: subs,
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

    fn show_menu(&mut self, menu: Entity<ContextMenu>, cx: &mut Context<Self>) {
        cx.subscribe(&menu, |s, _, _: &MenuClosed, cx| {
            s.menu = None;
            cx.notify();
        })
        .detach();
        self.menu = Some(menu);
        cx.notify();
    }

    /// A starred or reminded task's menu (MarkedTasks.tsx): its star, its reminder, its title.
    fn marked_menu(
        &mut self,
        t: &model::HTask,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::board::dialogs;
        self.marked_err = None;
        let now = self.app.read(cx).now();
        let this = cx.entity();
        let save: dialogs::SaveMarks = {
            let (this, t) = (this.clone(), t.clone());
            std::rc::Rc::new(move |patch, cx| {
                let t = t.clone();
                this.update(cx, |s, cx| s.save_marks(&t, patch, cx))
            })
        };
        let pick: dialogs::PickReminder = {
            let this = this.clone();
            std::rc::Rc::new(move |t, window, cx| {
                let t = t.clone();
                this.update(cx, |s, cx| {
                    let (client, now) = (s.app.read(cx).client.clone(), s.app.read(cx).now());
                    let close = cx.entity();
                    let d = cx.new(|cx| {
                        dialogs::ReminderDialog::new(
                            t,
                            client,
                            now,
                            move |_, cx| close.update(cx, |s, cx| s.close_marked_dialog(cx)),
                            window,
                            cx,
                        )
                    });
                    s.marked_dialog = Some(d.into());
                    cx.notify();
                })
            })
        };
        let rename = {
            let (this, t) = (this.clone(), t.clone());
            move |window: &mut Window, cx: &mut App| {
                let t = t.clone();
                this.update(cx, |s, cx| {
                    let client = s.app.read(cx).client.clone();
                    let close = cx.entity();
                    let d = cx.new(|cx| {
                        dialogs::TitleDialog::new(
                            t,
                            client,
                            move |_, cx| close.update(cx, |s, cx| s.close_marked_dialog(cx)),
                            window,
                            cx,
                        )
                    });
                    s.marked_dialog = Some(d.into());
                    cx.notify();
                })
            }
        };
        let items = vec![
            dialogs::star_item(t, save.clone()),
            dialogs::reminder_menu(t, now, save, pick).divider(),
            MenuItem::new("Set title…").divider().on_select(rename),
        ];
        let title = match &t.reminder {
            Some(note) => format!("{} · {note}", t.key),
            None => t.key.clone(),
        };
        let menu = cx.new(|cx| ContextMenu::new(at, Some(title.into()), items, window, cx));
        self.show_menu(menu, cx);
    }

    fn close_marked_dialog(&mut self, cx: &mut Context<Self>) {
        self.marked_dialog = None;
        cx.notify();
    }

    /// Saves a starred or reminded task's change of marks, saying why it failed.
    fn save_marks(&mut self, t: &model::HTask, patch: serde_json::Value, cx: &mut Context<Self>) {
        let Some(client) = self.app.read(cx).client.clone() else {
            return;
        };
        let (host, id) = (t.host_id.to_string(), t.id.clone());
        cx.spawn(async move |this, cx| {
            if let Err(e) = client.save_marks(&host, &id, patch).await {
                let _ = this.update(cx, |s, cx| {
                    s.marked_err = crate::task::model::error_text(&e);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// A project's menu (`useProjectMenus`): favourite, pin to every profile, hide.
    fn project_menu(
        &mut self,
        p: &HProject,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let marks = self.marks(cx);
        let key = hidden_key(p);
        let store = self.app.read(cx).store.clone();
        let toggle = |list: fn() -> storage::Json<Vec<String>>, on: bool, also_show: bool| {
            let (store, key) = (store.clone(), key.clone());
            move |_: &mut Window, _: &mut App| {
                let mut keys = list().get(&store);
                keys.retain(|k| *k != key);
                if on {
                    keys.push(key.clone());
                }
                list().set(&store, &keys);
                if also_show {
                    let mut hidden = storage::hidden_projects().get(&store);
                    hidden.retain(|k| *k != key);
                    storage::hidden_projects().set(&store, &hidden);
                }
            }
        };
        let fav = marks.is_favorite(p);
        let pinned = marks.is_pinned(p);
        let hidden = marks.hidden.contains(&key);
        let items = vec![
            MenuItem::new(if fav {
                "Remove from favorites"
            } else {
                "Add to favorites"
            })
            .on_select(toggle(storage::favorite_projects, !fav, !fav)),
            MenuItem::new(if pinned {
                "Unpin from every profile"
            } else {
                "Pin to every profile"
            })
            .on_select(toggle(storage::pinned_projects, !pinned, false)),
            MenuItem::new(if hidden {
                "Show in sidebar"
            } else {
                "Hide from sidebar"
            })
            .on_select(toggle(storage::hidden_projects, !hidden, false)),
        ];
        let menu =
            cx.new(|cx| ContextMenu::new(at, Some(p.name.clone().into()), items, window, cx));
        cx.subscribe(&menu, |s, _, _: &MenuClosed, cx| {
            s.menu = None;
            cx.notify();
        })
        .detach();
        self.menu = Some(menu);
        cx.notify();
    }

    /// A project's row (`ProjectRow`).
    #[allow(clippy::too_many_arguments)]
    fn project_row(
        &self,
        p: &HProject,
        dim: bool,
        stats: &SidebarStats,
        marks: &Marks,
        active: Option<&str>,
        active_project: Option<&str>,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
            .when(pin, |d| d.child(icon("pin", 11., theme::faint())))
            .when_some(
                owner.filter(|o| pin && Some(o.as_str()) != active),
                |d, o| d.child(profile_avatar(&o, true, 16., 9.)),
            );
        let id = p.id.clone();
        let menu_p = p.clone();
        nav_item(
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
            active_project == Some(p.id.as_str()),
            false,
            narrow,
            Some(right.into_any_element()),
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
        .into_any_element()
    }

    /// The starred tasks and those with a reminder (`MarkedTasks`).
    fn marked_tasks(
        &self,
        here: &Here,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let app = self.app.read(cx);
        let board = &app.board;
        let now = app.now();
        let ids: Vec<&str> = board.projects.iter().map(|p| p.id.as_str()).collect();
        let starred = model::starred_tasks(board.tasks.values(), &ids);
        let reminders = model::reminder_tasks(board.tasks.values());
        if starred.is_empty() && reminders.is_empty() && self.marked_err.is_none() {
            return None;
        }
        let collapsed: HashSet<String> = storage::collapsed_sections()
            .get(&app.store)
            .into_iter()
            .collect();
        let open_id = match &here.route {
            Route::Task { task_id } => Some(task_id.clone()),
            _ => here.panel_task.clone(),
        };
        let due = reminders.iter().filter(|t| model::is_due(t, now)).count();
        let app_entity = self.app.clone();
        let this = cx.entity();
        let row = |t: &model::HTask, right: AnyElement| {
            let id = t.id.clone();
            let app = app_entity.clone();
            let (this, menu_t) = (this.clone(), t.clone());
            nav_item(
                SharedString::from(format!("marked-{}", t.id)),
                div()
                    .font_family(theme::MONO)
                    .text_size(px(10.5))
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(t.key.clone())),
                t.title.clone(),
                open_id.as_deref() == Some(t.id.as_str()),
                false,
                narrow,
                Some(right),
            )
            .on_click(move |_, _, cx| app.update(cx, |a, cx| a.open_task(&id, cx)))
            .on_mouse_down(gpui::MouseButton::Right, move |e, window, cx| {
                cx.stop_propagation();
                this.update(cx, |s, cx| s.marked_menu(&menu_t, e.position, window, cx))
            })
            .into_any_element()
        };
        let mut sections: Vec<AnyElement> = vec![];
        let heading = |key: &'static str,
                       label: &'static str,
                       open: bool,
                       right: Option<AnyElement>,
                       cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("section-{key}")))
                .flex()
                .h(px(28.))
                .w_full()
                .items_center()
                .gap(px(4.))
                .px(px(8.))
                .cursor_pointer()
                .text_size(px(11.))
                .semibold()
                .text_color(theme::faint())
                .hover(|s| s.text_color(theme::muted()))
                .child(icon(
                    if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    12.,
                    theme::faint(),
                ))
                .child(
                    div().flex_1().child(
                        label
                            .to_uppercase()
                            .a11y(huntaway_a11y::text_node(label.to_string())),
                    ),
                )
                .children(right)
                .on_click(cx.listener(move |s, _, _, cx| s.toggle_section(key, cx)))
                .into_any_element()
        };
        if !starred.is_empty() {
            let open = !collapsed.contains("starred");
            let rows: Vec<AnyElement> = if open {
                starred
                    .iter()
                    .map(|t| row(t, star_filled(11., tw::amber_300()).into_any_element()))
                    .collect()
            } else {
                vec![]
            };
            sections.push(
                div()
                    .flex()
                    .flex_col()
                    .child(heading("starred", "Starred", open, None, cx))
                    .child(
                        div().flex().flex_col().gap(px(2.)).children(rows).a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Group).name("Starred"),
                        ),
                    )
                    .into_any_element(),
            );
        }
        if !reminders.is_empty() {
            let open = !collapsed.contains("reminders");
            let badge = crate::parts::attention_badge(due).map(IntoElement::into_any_element);
            let head = heading("reminders", "Reminders", open, badge, cx);
            let mut rows: Vec<AnyElement> = vec![];
            if open {
                for t in &reminders {
                    let on = model::is_due(t, now);
                    let color = if on { tw::amber_300() } else { theme::faint() };
                    rows.push(row(
                        t,
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(11.))
                            .text_color(color)
                            .child(icon(if on { "bell-ring" } else { "bell" }, 11., color))
                            .child(huntaway_a11y::text(
                                t.remind_at
                                    .as_deref()
                                    .map(|at| model::reminder_label(at, now))
                                    .unwrap_or_default(),
                            ))
                            .into_any_element(),
                    ));
                }
            }
            sections.push(
                div()
                    .flex()
                    .flex_col()
                    .child(head)
                    .child(div().flex().flex_col().gap(px(2.)).children(rows).a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Group).name("Reminders"),
                    ))
                    .into_any_element(),
            );
        }
        if let Some(err) = self.marked_err.clone() {
            sections.push(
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
                        huntaway_widgets::controls::IconButton::new(
                            "marked-error",
                            huntaway_widgets::Icon::X,
                            12.,
                        )
                        .title("Dismiss")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.marked_err = None;
                            cx.notify();
                        })),
                    )
                    .into_any_element(),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .pb(px(8.))
                .children(sections)
                .into_any_element(),
        )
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
        let restart = board.restart.clone();
        let status = app.server_status.clone();
        let stats = SidebarStats::new(&board);
        let marks = self.marks(cx);
        let lists = ProjectLists::new(&board, active.as_deref(), &marks);
        let collapsed = self.collapsed_groups(cx);
        let route_task = match &route {
            Route::Task { task_id } => board.tasks.get(task_id).cloned(),
            _ => None,
        };
        let active_project: Option<String> = match &route {
            Route::Board { project_id }
            | Route::ProjectSettings { project_id, .. }
            | Route::Learn { project_id, .. } => Some(project_id.clone()),
            _ => route_task.and_then(|t| t.project_id.clone()),
        };
        let app_entity = self.app.clone();

        // The header: the name, the connection's dot, and in the drawer its close button.
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(48.))
            .px(px(16.))
            .gap(px(8.))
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
            });

        // The active profile's assistant (`AssistantEntry`), where a connected host has the profile.
        let assistant = active.as_ref().and_then(|name| {
            let home = board.profiles.iter().find(|p| {
                &p.name == name
                    && board
                        .hosts
                        .iter()
                        .any(|h| *h.id == *p.host_id && h.connected)
            })?;
            let task = board.tasks.values().find(|t| {
                model::is_assistant(t) && t.host_id == home.host_id && t.profile_id == home.id
            });
            let running = task.is_some_and(|t| t.running);
            let attention =
                task.is_some_and(|t| t.status == huntaway_protocol::domain::Status::NeedsAttention);
            let name = name.clone();
            let on = matches!(&route, Route::Assistant { profile } if *profile == name);
            Some(
                div().px(px(8.)).pb(px(12.)).child(
                    nav_item(
                        "assistant",
                        icon("bot", 15., theme::muted()),
                        "Assistant",
                        on,
                        false,
                        narrow,
                        Some(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .when(running, |d| d.child(running_dot()))
                                .children(crate::parts::attention_badge(usize::from(attention)))
                                .into_any_element(),
                        ),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.go(
                            Route::Assistant {
                                profile: name.clone(),
                            },
                            cx,
                        )
                    })),
                ),
            )
        });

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
                let by = stats.by_profile.get(name).cloned().unwrap_or_default();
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
                let n = name.clone();
                nav_item(
                    SharedString::from(format!("profile-{name}")),
                    profile_avatar(name, several && Some(name) != active.as_ref(), 18., 10.),
                    name.clone(),
                    matches!(&route, Route::Profile { profile } if profile == name),
                    current,
                    narrow,
                    bar.map(IntoElement::into_any_element),
                )
                .on_click(
                    cx.listener(move |s, _, _, cx| s.go(Route::Profile { profile: n.clone() }, cx)),
                )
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
                nav_item(
                    "guide",
                    icon("circle-question-mark", 15., theme::muted()),
                    "Guide",
                    matches!(route, Route::Guide { .. }),
                    false,
                    narrow,
                    None,
                )
                .on_click(cx.listener(|s, _, _, cx| s.go(Route::Guide { page: None }, cx))),
            )
            .child(huntaway_a11y::close());

        // The plugins' pages (`PluginEntries`); none leaves no gap.
        let plugin_rows = (!plugins.is_empty()).then(|| {
            div()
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
        });

        let marked = self.marked_tasks(&here, narrow, cx);

        // The favourites.
        let favorites =
            (!lists.favorites.is_empty()).then(|| {
                let rows: Vec<AnyElement> = lists
                    .favorites
                    .iter()
                    .map(|p| {
                        self.project_row(
                            p,
                            false,
                            &stats,
                            &marks,
                            active.as_deref(),
                            active_project.as_deref(),
                            narrow,
                            cx,
                        )
                    })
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
                    .child(div().flex().flex_col().gap(px(2.)).children(rows).a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Group).name("Favorites"),
                    ))
            });

        // The projects by host, their groups and hidden ones (`HostProjects`).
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
                        .into_any_element(),
                );
            }
            for e in &g.entries {
                match e {
                    Entry::Project(p) => host_rows.push(
                        div()
                            .flex()
                            .child(self.project_row(
                                p,
                                false,
                                &stats,
                                &marks,
                                active.as_deref(),
                                active_project.as_deref(),
                                narrow,
                                cx,
                            ))
                            .into_any_element(),
                    ),
                    Entry::Group {
                        name,
                        host_id,
                        projects,
                    } => {
                        let key = model::group_key(host_id, name);
                        let open = !collapsed.contains(&key);
                        let empty = projects.is_empty();
                        let total = projects
                            .iter()
                            .map(|p| stats.of(&p.id))
                            .fold(stats.of(&format!("g:{key}")), |a, b| a + b);
                        let on_group = matches!(&route, Route::Group { host_id: h, group } if h == host_id && group == name);
                        let hides_active = !open
                            && projects
                                .iter()
                                .any(|p| active_project.as_deref() == Some(p.id.as_str()));
                        let lit = on_group || hides_active;
                        let (k1, h1, n1) = (key.clone(), host_id.clone(), name.clone());
                        let row = div()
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
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.toggle_group(k1.clone(), cx)
                                    }))
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("group-{key}")))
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
                                            .child(huntaway_a11y::text(name.clone())),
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
                            );
                        host_rows.push(row.into_any_element());
                        if open && !empty {
                            let inner: Vec<AnyElement> = projects
                                .iter()
                                .map(|p| {
                                    div()
                                        .flex()
                                        .child(self.project_row(
                                            p,
                                            false,
                                            &stats,
                                            &marks,
                                            active.as_deref(),
                                            active_project.as_deref(),
                                            narrow,
                                            cx,
                                        ))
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
                    nav_item(
                        SharedString::from(format!("hidden-{}", g.host.id)),
                        icon("eye-off", 14., theme::faint()),
                        format!("{} hidden", off.len()),
                        !open
                            && off
                                .iter()
                                .any(|p| active_project.as_deref() == Some(p.id.as_str())),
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
                                .child(self.project_row(
                                    p,
                                    true,
                                    &stats,
                                    &marks,
                                    active.as_deref(),
                                    active_project.as_deref(),
                                    narrow,
                                    cx,
                                ))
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
                host_rows.push(
                    nav_item(
                        SharedString::from(format!("orphan-{key}")),
                        icon("folder", 14., theme::faint()),
                        div().italic().child(huntaway_a11y::text(name.clone())),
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
                    .gap(px(2.))
                    .when(lists.grouped, |d| d.pb(px(8.)))
                    .children(host_rows)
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
                    .child(if board.projects.is_empty() {
                        "No projects yet".to_string()
                    } else {
                        format!(
                            "No projects in {} yet",
                            active.as_deref().unwrap_or("this profile")
                        )
                    })
                    .into_any_element(),
            );
        }

        // The Update button (settings/Server.tsx's `UpdateButton`): a restart under way, or commits the server isn't
        // running. HOOK(G5.1): it opens the restart dialog; until then, Settings.
        let update = {
            let busy = restart.as_ref().filter(|r| r.phase != "failed");
            let count = |k: &str| {
                status
                    .as_ref()
                    .and_then(|s| s.get(k))
                    .and_then(|v| v.as_array())
                    .map_or(0, Vec::len)
            };
            let deployed = count("deployed_commits");
            let pending = if deployed > 0 {
                deployed
            } else {
                count("new_commits")
            };
            let label = match busy {
                Some(r) => Some(
                    match r.phase.as_str() {
                        "starting" => "Starting…",
                        "building_ui" => "Building the UI…",
                        "building_server" => "Building the server…",
                        "downloading" => "Downloading the release…",
                        "verifying" => "Checking the download…",
                        "installing" => "Installing the release…",
                        "restarting" => "Restarting…",
                        other => other,
                    }
                    .to_string(),
                ),
                None if pending > 0 => Some(format!(
                    "{pending} new commit{} · {}",
                    if pending == 1 { "" } else { "s" },
                    if deployed > 0 { "Update" } else { "Restart" }
                )),
                None => None,
            };
            label.map(|l| {
                div()
                    .id("update")
                    .mb(px(4.))
                    .flex()
                    .h(px(32.))
                    .w_full()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(6.))
                    .bg(theme::alpha(theme::accent(), 0.1))
                    .hover(|s| s.bg(theme::alpha(theme::accent(), 0.15)))
                    .px(px(10.))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(theme::accent())
                    .child(icon(
                        if busy.is_some() {
                            "loader-circle"
                        } else {
                            "rotate-cw"
                        },
                        14.,
                        theme::accent(),
                    ))
                    .child(div().truncate().child(huntaway_a11y::text(l)))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.go(
                            Route::Settings {
                                tab: Some("server".into()),
                            },
                            cx,
                        )
                    }))
            })
        };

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
                    .child("PROJECTS".a11y(huntaway_a11y::text_node("Projects")))
                    .when_some(active.clone().filter(|_| several), |d, a| {
                        d.child(
                            div()
                                .font_weight(gpui::FontWeight::NORMAL)
                                .child(huntaway_a11y::text(" · "))
                                .child(
                                    div()
                                        .text_color(theme::accent())
                                        .child(huntaway_a11y::text(a)),
                                ),
                        )
                    }),
            )
            .child(
                // HOOK(G5.2): New project's dialog.
                div()
                    .id("add-project")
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
            .children(self.marked_dialog.clone())
    }
}
