//! The dialogs a project's menu in the sidebar opens: archiving it (settings/ArchivedProjects.tsx's
//! `ArchiveProjectModal`) and naming a group (sidebar/GroupNameModal.tsx), for a new group or a renamed one.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div,
    px,
};
use huntaway_client::board::HostItem;
use huntaway_client::route::{self, Route};
use huntaway_editor::TextInput;
use huntaway_protocol::domain::Project;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::Button;
use huntaway_widgets::modal::{Modal, modal_footer};
use huntaway_widgets::text::TextStyles as _;
use huntaway_widgets::theme;
use serde_json::json;

use crate::app::AppState;

type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

fn failed(e: &huntaway_client::CallError) -> String {
    crate::task::model::error_text(e).unwrap_or_default()
}

fn error_line(e: String) -> impl IntoElement {
    div()
        .text_tw_xs()
        .text_color(theme::tw::red_400())
        .child(huntaway_a11y::text(e))
}

// ---- Archive… -------------------------------------------------------------------------------------------------------

/// Archives a project, off the board until it's unarchived in Settings (`ArchiveProjectModal`).
pub struct ArchiveDialog {
    project: HostItem<Project>,
    app: Entity<AppState>,
    busy: bool,
    error: Option<String>,
    on_close: OnClose,
}

impl ArchiveDialog {
    pub fn new(
        project: HostItem<Project>,
        app: Entity<AppState>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            project,
            app,
            busy: false,
            error: None,
            on_close: Rc::new(on_close),
        }
    }

    fn archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.app.read(cx).client.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let (host, id) = (self.project.host_id.to_string(), self.project.id.clone());
        let (app, close) = (self.app.clone(), self.on_close.clone());
        cx.spawn_in(window, async move |this, cx| {
            let r = client
                .mutate(
                    &host,
                    "projects.update",
                    json!({"id": id, "patch": {"archived": true}}),
                )
                .await;
            if let Err(e) = r {
                let _ = this.update(cx, |d, cx| {
                    d.busy = false;
                    d.error = Some(failed(&e));
                    cx.notify();
                });
                return;
            }
            let _ = this.update_in(cx, |_, window, cx| close(window, cx));
            let _ = cx.update(|_, cx| {
                    // Off the page that showed it (its board, or one of its tasks): home, with the dialog closed too.
                    let a = app.read(cx);
                    let route = a.route();
                    let task = match &route {
                        Route::Task { task_id } => Some(task_id.clone()),
                        _ => a.router.panel().map(|p| p.task_id),
                    };
                    let here = matches!(&route, Route::Board { project_id } | Route::ProjectSettings { project_id, .. } if *project_id == id)
                        || task.is_some_and(|t| {
                            a.board.tasks.get(&t).and_then(|t| t.project_id.as_deref())
                                == Some(id.as_str())
                        });
                    let router = a.router.clone();
                    if here {
                        router.navigate(&route::href(&Route::Home), true);
                        app.update(cx, |_, cx| cx.notify());
                    }
            });
        })
        .detach();
    }
}

impl Render for ArchiveDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let close = self.on_close.clone();
        let cancel = close.clone();
        Modal::new(
            "archive-project",
            huntaway_a11y::text(format!("Archive {}", self.project.name)),
            move |w, cx| close(w, cx),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(
                    div()
                        .text_px(13.)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(
                            "The project goes off the board: out of the sidebar, the inbox and its group, and agents \
                             can't add tasks to it. Its tasks, worktrees and branches are kept. To bring it back, \
                             unarchive it in Settings → Archived projects.",
                        )),
                )
                .child(
                    modal_footer()
                        .children(self.error.clone().map(error_line))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    Button::new("archive-cancel")
                                        .ghost()
                                        .label("Cancel")
                                        .on_click(move |_, w, cx| cancel(w, cx)),
                                )
                                .child(
                                    Button::new("archive-project")
                                        .primary()
                                        .icon(Icon::Archive, 13.)
                                        .label("Archive project")
                                        .disabled(self.busy)
                                        .on_click(move |_, w, cx| {
                                            this.update(cx, |d, cx| d.archive(w, cx))
                                        }),
                                ),
                        ),
                ),
        )
    }
}

// ---- A group's name -------------------------------------------------------------------------------------------------

/// Names a new group for `projects`, or renames theirs (`GroupNameModal` with `useGroupActions`' `saveName`).
pub struct GroupNameDialog {
    title: String,
    /// The group's name before (a rename), or "" for a new one.
    initial: String,
    projects: Vec<HostItem<Project>>,
    app: Entity<AppState>,
    input: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
    on_close: OnClose,
}

impl GroupNameDialog {
    pub fn new(
        title: String,
        initial: String,
        projects: Vec<HostItem<Project>>,
        app: Entity<AppState>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_text(&initial)
                .with_placeholder("Group name")
                .with_max_len(Some(100))
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        Self {
            title,
            initial,
            projects,
            app,
            input,
            busy: false,
            error: None,
            on_close: Rc::new(on_close),
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.input.read(cx).text().trim().to_string();
        if name.is_empty() || self.busy {
            return;
        }
        let Some(client) = self.app.read(cx).client.clone() else {
            return;
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let calls: Vec<(String, String)> = self
            .projects
            .iter()
            .map(|p| (p.host_id.to_string(), p.id.clone()))
            .collect();
        let host = calls.first().map(|c| c.0.clone()).unwrap_or_default();
        let initial = self.initial.clone();
        let (app, close) = (self.app.clone(), self.on_close.clone());
        cx.spawn_in(window, async move |this, cx| {
            let mut err = None;
            for (h, id) in calls {
                if let Err(e) = client
                    .mutate(
                        &h,
                        "projects.update",
                        json!({"id": id, "patch": {"group_name": name}}),
                    )
                    .await
                {
                    err.get_or_insert(failed(&e));
                }
            }
            if let Some(e) = err {
                let _ = this.update(cx, |d, cx| {
                    d.busy = false;
                    d.error = Some(e);
                    cx.notify();
                });
                return;
            }
            let _ = this.update_in(cx, |_, window, cx| close(window, cx));
            // With the dialog closed too.
            let _ = cx.update(|_, cx| {
                if !initial.is_empty() {
                    let a = app.read(cx);
                    // Off the board of the group as it was named, to the renamed one's; a renamed group stays
                    // collapsed (or open).
                    if a.route()
                        == (Route::Group {
                            host_id: host.clone(),
                            group: initial.clone(),
                        })
                    {
                        a.router.navigate(
                            &route::href(&Route::Group {
                                host_id: host.clone(),
                                group: name.clone(),
                            }),
                            true,
                        );
                    }
                    let store = a.store.clone();
                    let old = crate::model::group_key(&host, &initial);
                    let mut keys = huntaway_client::storage::collapsed_groups().get(&store);
                    if keys.contains(&old) {
                        keys.retain(|k| *k != old);
                        keys.push(crate::model::group_key(&host, &name));
                        huntaway_client::storage::collapsed_groups().set(&store, &keys);
                    }
                    app.update(cx, |_, cx| cx.notify());
                }
            });
        })
        .detach();
    }
}

impl Render for GroupNameDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let save: OnClose = Rc::new(move |w, cx| this.update(cx, |d, cx| d.save(w, cx)));
        let close = self.on_close.clone();
        let cancel = close.clone();
        let disabled = self.busy || self.input.read(cx).text().trim().is_empty();
        let submit = save.clone();
        Modal::new(
            "group-name",
            huntaway_a11y::text(self.title.clone()),
            move |w, cx| close(w, cx),
        )
        .max_width(384.)
        .on_submit(move |w, cx| submit(w, cx))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(self.input.clone())
                .child(
                    modal_footer()
                        .children(self.error.clone().map(error_line))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    Button::new("group-cancel")
                                        .ghost()
                                        .label("Cancel")
                                        .on_click(move |_, w, cx| cancel(w, cx)),
                                )
                                .child(
                                    Button::new("group-save")
                                        .primary()
                                        .label("Save")
                                        .disabled(disabled)
                                        .on_click(move |_, w, cx| save(w, cx)),
                                ),
                        ),
                ),
        )
    }
}
