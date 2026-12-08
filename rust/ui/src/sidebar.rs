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
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, Status as WStatus};

use crate::app::AppState;
use crate::model::{self, Entry, HProject, Marks, ProjectLists, SidebarStats, Stats, hidden_key};
use crate::parts::{
    Weight, counts, icon, nav_item, nav_item_titled, profile_avatar, star_filled, text,
};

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
        }
    }

    /// The Update button's restart dialog, over this board's own server as its status is now.
    fn open_restart(&mut self, kind: crate::restart::Kind, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let (Some(client), Some(status), Some(host)) = (
            app.client.clone(),
            app.server_status.clone(),
            app.board.local_host_id.clone(),
        ) else {
            return;
        };
        let this = cx.entity().downgrade();
        let dialog = cx.new(|cx| {
            crate::restart::RestartDialog::new(
                client,
                host,
                false,
                status,
                kind,
                move |cx| {
                    let _ = this.update(cx, |s, cx| {
                        s.restart = None;
                        cx.notify();
                    });
                },
                None,
                cx,
            )
        });
        self.restart = Some(dialog);
        cx.notify();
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

    fn show_menu(
        &mut self,
        at: Point<Pixels>,
        title: String,
        items: Vec<MenuItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = cx.new(|cx| ContextMenu::new(at, Some(title.into()), items, window, cx));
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
        self.show_menu(at, title, items, window, cx);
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
        let saving = client.save_marks(&host, &id, patch);
        cx.spawn(async move |this, cx| {
            if let Err(e) = saving.await {
                let _ = this.update(cx, |s, cx| {
                    s.marked_err = crate::task::model::error_text(&e);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Puts `list` in group `name` (None takes them out of theirs); the sidebar says why if it fails. `then` runs once
    /// it has worked.
    fn set_group(
        &mut self,
        list: Vec<HProject>,
        name: Option<String>,
        then: impl FnOnce(&mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.app.read(cx).client.clone() else {
            return;
        };
        self.group_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut err = None;
            for p in list {
                if let Err(e) = client
                    .mutate(
                        &p.host_id,
                        "projects.update",
                        serde_json::json!({"id": p.id, "patch": {"group_name": name}}),
                    )
                    .await
                {
                    err.get_or_insert(crate::task::model::error_text(&e).unwrap_or_default());
                }
            }
            let _ = this.update(cx, |s, cx| {
                match err {
                    Some(e) => s.group_error = Some(e),
                    None => then(cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the dialog that names a group for `projects` (`initial` its name before, for a rename).
    fn name_group(
        &mut self,
        title: String,
        initial: String,
        projects: Vec<HProject>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (app, this) = (self.app.clone(), cx.entity());
        let d = cx.new(|cx| {
            crate::project_dialogs::GroupNameDialog::new(
                title,
                initial,
                projects,
                app,
                move |_, cx| {
                    this.update(cx, |s, cx| {
                        s.dialog = None;
                        cx.notify();
                    })
                },
                window,
                cx,
            )
        });
        self.dialog = Some(d.into());
        cx.notify();
    }

    fn archive(&mut self, p: HProject, cx: &mut Context<Self>) {
        let (app, this) = (self.app.clone(), cx.entity());
        let d = cx.new(|_| {
            crate::project_dialogs::ArchiveDialog::new(p, app, move |_, cx| {
                this.update(cx, |s, cx| {
                    s.dialog = None;
                    cx.notify();
                })
            })
        });
        self.dialog = Some(d.into());
        cx.notify();
    }

    /// Sets each of `list` hidden, pinned or a favourite (`on`), in the set `list_of` keeps; a favourite is shown too.
    fn mark(
        store: &storage::Store,
        list_of: fn() -> storage::Json<Vec<String>>,
        projects: &[HProject],
        on: bool,
        also_show: bool,
    ) {
        let mut keys = list_of().get(store);
        for p in projects {
            let key = hidden_key(p);
            keys.retain(|k| *k != key);
            if on {
                keys.push(key);
            }
        }
        list_of().set(store, &keys);
        if also_show {
            let mut hidden = storage::hidden_projects().get(store);
            hidden.retain(|k| !projects.iter().any(|p| hidden_key(p) == *k));
            storage::hidden_projects().set(store, &hidden);
        }
    }

    /// A project's menu (`useProjectMenus`' `projectMenu`): the groups to put it in, favourite, pin to every profile,
    /// hide, archive.
    fn project_menu(
        &mut self,
        p: &HProject,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let marks = self.marks(cx);
        let key = hidden_key(p);
        let app = self.app.read(cx);
        let store = app.store.clone();
        let names = huntaway_client::page::profile_names(&app.board);
        // The groups of the project's profile on its host, in the sidebar's order (`profileGroupNames`).
        let mut groups: Vec<String> = vec![];
        for q in app.board.projects.iter() {
            if q.host_id == p.host_id
                && q.profile_id == p.profile_id
                && let Some(g) = &q.group_name
                && !groups.contains(g)
            {
                groups.push(g.clone());
            }
        }
        let this = cx.entity();
        let mut items: Vec<MenuItem> = groups
            .into_iter()
            .map(|name| {
                let (this, p, n) = (this.clone(), p.clone(), name.clone());
                MenuItem::new(name.clone())
                    .checked(p.group_name.as_deref() == Some(name.as_str()))
                    .on_select(move |_, cx| {
                        let (p, n) = (p.clone(), n.clone());
                        this.update(cx, |s, cx| s.set_group(vec![p], Some(n), |_| {}, cx))
                    })
            })
            .collect();
        {
            let (this, q) = (this.clone(), p.clone());
            items.push(MenuItem::new("New group…").on_select(move |window, cx| {
                let q = q.clone();
                this.update(cx, |s, cx| {
                    s.name_group(
                        format!("New group for {}", q.name),
                        String::new(),
                        vec![q],
                        window,
                        cx,
                    )
                })
            }));
        }
        {
            let (this, q) = (this.clone(), p.clone());
            items.push(
                MenuItem::new("No group")
                    .checked(p.group_name.is_none())
                    .on_select(move |_, cx| {
                        let q = q.clone();
                        this.update(cx, |s, cx| s.set_group(vec![q], None, |_| {}, cx))
                    }),
            );
        }
        let fav = marks.favorites.contains(&key);
        let pinned = marks.is_pinned(p);
        let hidden = marks.hidden.contains(&key);
        let with = |list: fn() -> storage::Json<Vec<String>>, on: bool, show: bool| {
            let (store, q, app) = (store.clone(), p.clone(), self.app.clone());
            move |_: &mut Window, cx: &mut App| {
                Self::mark(&store, list, std::slice::from_ref(&q), on, show);
                app.update(cx, |_, cx| cx.notify());
            }
        };
        items.push(
            MenuItem::new(if fav {
                "Remove from favorites"
            } else {
                "Add to favorites"
            })
            .divider()
            .on_select(with(storage::favorite_projects, !fav, !fav)),
        );
        if names.len() > 1 || pinned {
            items.push(
                MenuItem::new(if pinned {
                    "Unpin"
                } else {
                    "Pin to every profile"
                })
                .on_select(with(storage::pinned_projects, !pinned, false)),
            );
        }
        items.push(
            MenuItem::new(if hidden {
                "Show in sidebar"
            } else {
                "Hide from sidebar"
            })
            .on_select(with(storage::hidden_projects, !hidden, false)),
        );
        {
            let (this, q) = (this.clone(), p.clone());
            items.push(MenuItem::new("Archive…").on_select(move |_, cx| {
                let q = q.clone();
                this.update(cx, |s, cx| s.archive(q, cx))
            }));
        }
        self.show_menu(at, format!("Group {} in", p.name), items, window, cx);
    }

    /// A group's menu (`groupMenu`): rename it, ungroup it, pin its projects to every profile, hide them. `all` is the
    /// group's projects of every profile, `listed` those the sidebar lists.
    fn group_menu(
        &mut self,
        name: String,
        host_id: String,
        listed: Vec<HProject>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let marks = self.marks(cx);
        let app = self.app.read(cx);
        let store = app.store.clone();
        let names = huntaway_client::page::profile_names(&app.board);
        let all: Vec<HProject> = app
            .board
            .projects
            .iter()
            .filter(|p| *p.host_id == *host_id && p.group_name.as_deref() == Some(name.as_str()))
            .cloned()
            .collect();
        let this = cx.entity();
        let mut items = vec![];
        {
            let (this, all, n) = (this.clone(), all.clone(), name.clone());
            items.push(MenuItem::new("Rename group…").on_select(move |window, cx| {
                let (all, n) = (all.clone(), n.clone());
                this.update(cx, |s, cx| {
                    s.name_group(format!("Rename {n}"), n.clone(), all, window, cx)
                })
            }));
        }
        {
            let (this, all, n, h) = (this.clone(), all.clone(), name.clone(), host_id.clone());
            let app = self.app.clone();
            items.push(MenuItem::new("Ungroup").on_select(move |_, cx| {
                let (all, n, h, app) = (all.clone(), n.clone(), h.clone(), app.clone());
                let first = all.first().map(|p| p.id.clone());
                this.update(cx, |s, cx| {
                    s.set_group(
                        all,
                        None,
                        move |cx| {
                            // Off the board of the group that's gone.
                            let a = app.read(cx);
                            if let Some(id) = first
                                && a.route()
                                    == (Route::Group {
                                        host_id: h,
                                        group: n,
                                    })
                            {
                                a.router.navigate(
                                    &huntaway_client::route::href(&Route::Board { project_id: id }),
                                    true,
                                );
                                app.update(cx, |_, cx| cx.notify());
                            }
                        },
                        cx,
                    )
                })
            }));
        }
        let any_pinned = listed.iter().any(|p| marks.is_pinned(p));
        if names.len() > 1 || any_pinned {
            let all_pinned = listed.iter().all(|p| marks.is_pinned(p));
            let (store, list, app) = (store.clone(), listed.clone(), self.app.clone());
            items.push(
                MenuItem::new(if all_pinned {
                    "Unpin"
                } else {
                    "Pin to every profile"
                })
                .divider()
                .on_select(move |_, cx| {
                    Self::mark(&store, storage::pinned_projects, &list, !all_pinned, false);
                    app.update(cx, |_, cx| cx.notify());
                }),
            );
        }
        {
            let (store, list, app) = (store.clone(), listed.clone(), self.app.clone());
            let item = MenuItem::new("Hide from sidebar").on_select(move |_, cx| {
                Self::mark(&store, storage::hidden_projects, &list, true, false);
                app.update(cx, |_, cx| cx.notify());
            });
            items.push(if names.len() < 2 && !any_pinned {
                item.divider()
            } else {
                item
            });
        }
        self.show_menu(at, name, items, window, cx);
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
        let row = nav_item(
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
            active_project == Some(p.id.as_str()) && !learn_open,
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
        );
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
            | Route::Images { project_id }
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
                div()
                    .child(huntaway_a11y::open(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Navigation).name("Assistant"),
                    ))
                    .px(px(8.))
                    .pb(px(12.))
                    .child(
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
                    )
                    .child(huntaway_a11y::close()),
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
                        let (h2, n2) = (host_id.clone(), name.clone());
                        let listed: Vec<HProject> = projects.to_vec();
                        let row = div()
                            .id(SharedString::from(format!("group-row-{key}")))
                            .on_mouse_down(
                                gpui::MouseButton::Right,
                                cx.listener(move |s, e: &gpui::MouseDownEvent, window, cx| {
                                    s.group_menu(
                                        n2.clone(),
                                        h2.clone(),
                                        listed.clone(),
                                        e.position,
                                        window,
                                        cx,
                                    )
                                }),
                            )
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
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.toggle_group(k1.clone(), cx)
                                    }))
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
                                    .a11y(
                                        huntaway_a11y::Node::new(huntaway_a11y::Role::Group)
                                            .name(name.clone()),
                                    )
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
                    nav_item_titled(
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

        // The Update button (settings/Server.tsx's `UpdateButton`): a restart under way, commits the server isn't
        // running, or a newer release downloaded and ready. It opens the restart dialog.
        let release = status
            .as_ref()
            .and_then(crate::settings::server_staged_release);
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
                None if release.is_some() => {
                    Some(format!("v{} · Update", release.clone().unwrap_or_default()))
                }
                None if pending > 0 => Some(format!(
                    "{pending} new commit{} · {}",
                    if pending == 1 { "" } else { "s" },
                    if deployed > 0 { "Update" } else { "Restart" }
                )),
                None => None,
            };
            let kind = if release.is_some() {
                crate::restart::Kind::Release
            } else if deployed > 0 {
                crate::restart::Kind::Update
            } else {
                crate::restart::Kind::Restart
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
                    .on_click(cx.listener(move |s, _, _, cx| s.open_restart(kind, cx)))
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
                    .children(crate::notices::reload_button(restart.is_some(), cx))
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
