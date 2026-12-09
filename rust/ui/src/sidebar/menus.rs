//! The sidebar's menus: a project's, a group's (useProjectMenus.tsx), a profile's (ProfileNav.tsx), and a starred or
//! reminded task's, and what they change.

use gpui::{App, Context, Pixels, Point, Window, prelude::*};
use huntaway_client::route::{Route, href};
use huntaway_client::storage;
use huntaway_widgets::menu::{ContextMenu, MenuClosed, MenuItem};

use super::Sidebar;
use crate::model::{self, HProject, hidden_key};

/// "Open in new window" for page `to` (`newWindowItems`, HA-298), where the platform opens them.
fn new_window_item(to: &Route, cx: &App) -> Option<MenuItem> {
    let open = huntaway_widgets::window_controls::opener(cx)?;
    let at = href(to);
    Some(MenuItem::new("Open in new window").on_select(move |_, _| open(&at)))
}

impl Sidebar {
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
    pub(super) fn marked_menu(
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
    /// hide, archive, open in a new window.
    pub(super) fn project_menu(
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
        let board = Route::Board {
            project_id: p.id.clone(),
        };
        items.extend(new_window_item(&board, cx).map(MenuItem::divider));
        self.show_menu(at, format!("Group {} in", p.name), items, window, cx);
    }

    /// A profile's menu (ProfileNav's): its board in a window of its own, where there are more windows; else there's no
    /// menu.
    pub(super) fn profile_menu(
        &mut self,
        name: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let board = Route::Profile {
            profile: name.to_owned(),
        };
        if let Some(item) = new_window_item(&board, cx) {
            self.show_menu(at, name.to_owned(), vec![item], window, cx);
        }
    }

    /// A group's menu (`groupMenu`): rename it, ungroup it, pin its projects to every profile, hide them. `all` is the
    /// group's projects of every profile, `listed` those the sidebar lists.
    pub(super) fn group_menu(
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
}
