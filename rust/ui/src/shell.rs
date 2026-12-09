//! The page (App.tsx): the sidebar beside the page the route opens, or in the narrow layout a drawer over it; the
//! boards, and a word in place of each page later tasks port; a task opened over a board (G3.1's view, a placeholder
//! here); the page's shortcuts (shortcuts.ts, usePageShortcuts.ts); loading, offline and error states.

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    ParentElement, Render, Styled, Subscription, Window, div, prelude::*, px,
};
use huntaway_client::route::{self, Route};
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::modal::backdrop;
use huntaway_widgets::text::page;
use huntaway_widgets::theme;
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, icon};

use crate::app::AppState;
use crate::board::TaskBoard;
use crate::model::{self, BoardKind};
use crate::parts::{Weight, text};
use crate::sidebar::Sidebar;

/// Shortcuts that can be changed in Settings (shortcuts.ts's `SHORTCUTS`), with their default keys. The keys picked
/// are kept in `ia.shortcuts`.
const SHORTCUTS: [(&str, &str); 4] = [
    ("profile.next", "p"),
    ("profile.previous", "P"),
    ("assistant", "a"),
    ("search", "/"),
];

pub struct Shell {
    pub app: Entity<AppState>,
    sidebar: Entity<Sidebar>,
    drawer: Entity<Sidebar>,
    /// The board on show, by its key (`boardKey`), kept while the route stays on it.
    board: Option<(String, Entity<TaskBoard>)>,
    /// G5.4's Analytics page, kept while the route stays on it.
    analytics: Option<Entity<crate::analytics::Analytics>>,
    /// G5.1/G5.2: the settings, a host's page or a project's settings, kept while the route stays on one of them (it
    /// follows the route between them itself).
    settings: Option<Entity<crate::settings::SettingsPage>>,
    /// A board with no profiles: its welcome page (Onboarding.tsx).
    onboarding: Option<Entity<crate::settings::SettingsPage>>,
    /// G4.3: a Learn page or a subject's page, kept while the route stays on it.
    learn: Option<LearnView>,
    /// HE-148: a project's generated images, kept while the route stays on them.
    gallery: Option<Entity<crate::images::gallery::GalleryPage>>,
    /// G5.5: a plugin's page, kept while the route stays on one.
    plugin_page: Option<Entity<crate::plugins::PluginPage>>,
    /// G5.5: the guide, kept while the route stays on it.
    guide: Option<Entity<crate::guide::GuidePage>>,
    /// G3.1's frame for the route's task (`?task=`, `?modal=`) over the page, once there's a client to read it with; a
    /// fixture's board shows a placeholder.
    task_panel: Option<Entity<crate::task::TaskPanel>>,
    /// The tasks made from one prompt compared over the whole page (`&compare`, R7.14), kept while the route's task
    /// is the same.
    compare: Option<Entity<crate::changes::compare::CompareView>>,
    /// Shows the route's task over any page (`?page=task`), not only over a board.
    pub any_page_panel: bool,
    /// Called once the task panel has drawn its task.
    panel_drawn: Option<Box<dyn FnOnce()>>,
    focus: FocusHandle,
    /// Called once it has drawn a board (the web build marks the page for scripts/ui-compare.mjs).
    on_drawn: Option<Box<dyn FnOnce()>>,
    /// HE-64: the profile and page this tab kept as its place last, which it keeps again only once either moves (as
    /// the React app's effect does): kept on every draw, two tabs on different pages of a profile wrote theirs over
    /// each other's for good, each woken by the other's `storage` event.
    kept_place: Option<(String, String)>,
    /// The active profile's tint, as the board shows it, once it's known.
    tint: Option<Option<String>>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Shell {
    pub fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::app::set_page(&app, cx);
        crate::tint::set_up(&app.read(cx).store.clone(), cx);
        crate::markdown_ready(cx);
        let sidebar = cx.new(|cx| Sidebar::new(app.clone(), false, cx));
        let drawer = cx.new(|cx| Sidebar::new(app.clone(), true, cx));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Each move of the route draws the page again (the back and forward buttons too).
        let changes = app.read(cx).router.location.changes();
        let store_changes = app.read(cx).store.changes.changes();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut both = futures::stream::select(changes, store_changes);
            while both.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        })
        .detach();
        let subs = vec![
            cx.observe(&app, |_, _, cx| cx.notify()),
            // Keys 1-9 with nothing on the page focused (what was went with the frame it was in), which `on_key` doesn't
            // hear. The page has the keyboard from then on, so the key held down is heard there, and left alone.
            cx.observe_keystrokes(|this, e, window, cx| {
                let m = &e.keystroke.modifiers;
                // A card's field that isn't drawn (a list drops the rows far off screen) still has the keyboard.
                if m.control
                    || m.platform
                    || m.alt
                    || this.focus.contains_focused(window, cx)
                    || crate::thread::field_focused(window, cx)
                {
                    return;
                }
                let key = e.keystroke.key_char.as_ref().unwrap_or(&e.keystroke.key);
                if this.digit(key, window, cx) && !this.focus.contains_focused(window, cx) {
                    window.focus(&this.focus, cx);
                }
            }),
        ];
        Self {
            app,
            sidebar,
            drawer,
            board: None,
            analytics: None,
            settings: None,
            onboarding: None,
            learn: None,
            gallery: None,
            plugin_page: None,
            guide: None,
            task_panel: None,
            compare: None,
            any_page_panel: false,
            panel_drawn: None,
            focus,
            on_drawn: None,
            kept_place: None,
            tint: None,
            _subscriptions: subs,
        }
    }

    /// Calls `f` once the task panel has drawn the route's task.
    pub fn on_panel_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.panel_drawn = Some(Box::new(f));
    }

    /// G3.1's `TaskPanel` over the page, made once the page has a client.
    fn task_panel(
        &mut self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::task::TaskPanel>> {
        let app = self.app.read(cx);
        let client = app.client.clone()?;
        if self.task_panel.is_none() {
            let (router, store) = (app.router.clone(), app.store.clone());
            let any_page = self.any_page_panel;
            let drawn = self.panel_drawn.take();
            self.task_panel = Some(cx.new(|cx| {
                let mut p = crate::task::TaskPanel::new(client, router, Some(store), cx);
                p.any_page = any_page;
                if let Some(f) = drawn {
                    p.on_drawn(f);
                }
                p
            }));
        }
        let p = self.task_panel.clone()?;
        let left = if narrow { 0. } else { crate::sidebar::WIDTH };
        p.update(cx, |p, cx| p.set_content_left(left, cx));
        Some(p)
    }

    /// The board on show, if the route shows one.
    pub fn board(&self) -> Option<Entity<TaskBoard>> {
        self.board.as_ref().map(|(_, b)| b.clone())
    }

    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    /// A shortcut's key: the one picked in this browser, or its default.
    fn shortcut(&self, id: &str, cx: &App) -> String {
        let saved = self
            .app
            .read(cx)
            .store
            .raw("ia.shortcuts")
            .and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok());
        saved
            .as_ref()
            .and_then(|v| v.get(id))
            .and_then(|v| v.as_str())
            .filter(|k| k.chars().count() == 1 && !k.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                SHORTCUTS
                    .iter()
                    .find(|(i, _)| *i == id)
                    .map_or(String::new(), |(_, k)| (*k).to_owned())
            })
    }

    /// The page's keys (`usePageShortcuts`, `SearchBox`'s "/", Escape): only while no field has the keyboard.
    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.control || k.modifiers.platform || k.modifiers.alt || e.is_held {
            return;
        }
        // As a page's keys skip what's typed in a field: a text field, the code editor or a terminal has the keyboard.
        let in_field = window.context_stack().iter().any(|c| {
            c.contains("TextInput")
                || c.contains(huntaway_editor::code::CODE_CONTEXT)
                || c.contains("Terminal")
        });
        let key = k.key_char.clone().unwrap_or_else(|| k.key.clone());
        if k.key == "escape" {
            // The board's Filter menu closes first (`useDismiss`), and the Escape goes no further.
            if let Some((_, b)) = &self.board
                && b.read(cx).filter_open
            {
                b.update(cx, |b, cx| {
                    b.filter_open = false;
                    cx.notify();
                });
                cx.stop_propagation();
                return;
            }
            let app = self.app.read(cx);
            if app.drawer_open {
                self.app.update(cx, |a, cx| {
                    a.drawer_open = false;
                    cx.notify();
                });
            } else if !in_field && app.router.task_modal().is_some() {
                // A task over the page that hasn't the keyboard (it was opened from a menu): TaskModal's Escape.
                cx.stop_propagation();
                if !crate::thread::agents::escape(cx) {
                    self.app.read(cx).router.close_task_modal(false);
                }
            } else if !in_field && !app.picked.is_empty() {
                self.app.update(cx, |a, cx| a.set_picked([], cx));
            } else if !in_field && app.router.panel().is_some() {
                if crate::thread::agents::escape(cx) {
                    return;
                }
                let app = self.app.read(cx);
                app.router.close_task(false);
                cx.notify();
            }
            return;
        }
        if in_field {
            return;
        }
        if self.digit(&key, window, cx) {
            cx.stop_propagation();
            return;
        }
        // Nor while a dialog, a task over the page or the comparison is open (`forPage`): it would leave with it.
        if huntaway_widgets::modal::any_open()
            || huntaway_widgets::modal::overlay_shown()
            || self.app.read(cx).router.task_modal().is_some()
            || self.app.read(cx).router.panel().is_some_and(|p| p.compare)
        {
            return;
        }
        if key == self.shortcut("search", cx) {
            if let Some((_, b)) = &self.board {
                b.update(cx, |b, cx| b.focus_search(window, cx));
                cx.stop_propagation();
            }
            return;
        }
        let step: i32 = if key == self.shortcut("profile.next", cx) {
            1
        } else if key == self.shortcut("profile.previous", cx) {
            -1
        } else {
            0
        };
        let assistant = key == self.shortcut("assistant", cx);
        if step == 0 && !assistant {
            return;
        }
        // The Changes tab's keys are its own (`data-own-keys`), whether or not it has one for this key.
        if window
            .context_stack()
            .iter()
            .any(|c| c.contains("ChangesView"))
        {
            return;
        }
        let app = self.app.read(cx);
        let names = huntaway_client::page::profile_names(&app.board);
        let Some(current) = huntaway_client::page::active_for(&app.board, &app.store, &app.route())
        else {
            return;
        };
        let Some(i) = names.iter().position(|n| *n == current) else {
            return;
        };
        if step == 0 {
            // As the sidebar has no Assistant row for a profile without one.
            if crate::assistant::assistant_home(&app.board, &current).is_none() {
                return;
            }
            cx.stop_propagation();
            let route = Route::Assistant { profile: current };
            self.app.update(cx, |a, cx| a.go(&route, cx));
            return;
        }
        if names.len() < 2 {
            return;
        }
        let n = names.len() as i32;
        let next = names[((i as i32 + step + n) % n) as usize].clone();
        cx.stop_propagation();
        // At the page it was last on, as clicking it in the sidebar opens (HE-64).
        self.app.update(cx, |a, cx| a.switch_profile(&next, cx));
    }

    /// Keys 1-9 answer the latest question card on screen, wherever on the page the keyboard is. Not one behind a
    /// dialog, a picture or a page over the whole window, or the comparison (whose keys 1-9 are its own).
    fn digit(&self, key: &str, window: &mut Window, cx: &mut App) -> bool {
        let Some(n) = key.parse().ok().filter(|n| (1..=9).contains(n)) else {
            return false;
        };
        use huntaway_widgets::modal;
        let comparing = self.app.read(cx).router.panel().is_some_and(|p| p.compare);
        if modal::any_open() || modal::overlay_shown() {
            return false;
        }
        let only = self
            .task_panel
            .as_ref()
            .and_then(|p| p.read(cx).modal_thread(cx));
        match only {
            Some(None) => false,
            None if comparing => false,
            Some(only) => crate::thread::digit(n, only.as_ref(), window, cx),
            None => crate::thread::digit(n, None, window, cx),
        }
    }

    /// The board the route shows, made anew when it's another board.
    fn board_for(
        &mut self,
        kind: BoardKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TaskBoard> {
        let key = kind.key();
        // The stacks, the pens' labels and the graph are the board's.
        let extras = self.app.read(cx).extras.clone();
        if let Some(e) = &extras {
            e.update(cx, |e, cx| e.set_scope(&kind, cx));
        }
        if let Some((k, b)) = &self.board
            && *k == key
        {
            let b = b.clone();
            b.update(cx, |b, _| b.kind = kind);
            return b;
        }
        if let Some(e) = &extras {
            e.update(cx, |e, cx| e.board_opened(cx));
        }
        let app = self.app.clone();
        let b = cx.new(|cx| TaskBoard::new(app, kind, window, cx));
        self.board = Some((key, b.clone()));
        b
    }

    /// The page the route opens.
    fn page(&mut self, route: &Route, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let board = self.app.read(cx).board.clone();
        let words = |t: String| {
            div()
                .p(px(32.))
                .text_color(theme::muted())
                .child(huntaway_a11y::text(t))
                .into_any_element()
        };
        match route {
            Route::Profile { profile } => {
                let kind = BoardKind::profile(&board, profile);
                if matches!(&kind, BoardKind::Profile { ids, .. } if ids.is_empty()) {
                    self.board = None;
                    return words(
                        if board.loaded {
                            "Profile not found."
                        } else {
                            "Loading…"
                        }
                        .into(),
                    );
                }
                self.board_for(kind, window, cx).into_any_element()
            }
            Route::Board { project_id } => {
                let Some(p) = board.projects.iter().find(|p| &p.id == project_id) else {
                    self.board = None;
                    if let Some(a) = board.archived.iter().find(|p| &p.id == project_id) {
                        let app = self.app.clone();
                        return div()
                            .p(px(32.))
                            .flex()
                            .flex_wrap()
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(format!(
                                "{} is archived.\u{a0}",
                                a.name
                            )))
                            .child(
                                div()
                                    .id("unarchive-in-settings")
                                    .child(huntaway_a11y::open(huntaway_a11y::button(
                                        "Unarchive it in Settings",
                                    )))
                                    .cursor_pointer()
                                    .text_color(theme::accent())
                                    .hover(|s| s.underline())
                                    .child("Unarchive it in Settings")
                                    .on_click(move |_, _, cx| {
                                        app.update(cx, |a, cx| {
                                            a.go(
                                                &Route::Settings {
                                                    tab: Some("archived".into()),
                                                },
                                                cx,
                                            )
                                        })
                                    }),
                            )
                            .child(huntaway_a11y::text("\u{a0}to see its board."))
                            .into_any_element();
                    }
                    return words("Project not found.".into());
                };
                // A folder that can't have worktrees yet shows its setup in the board's place (WorktreeSetup.tsx).
                if crate::worktree_setup::needs_worktree_setup(p)
                    && let Some(client) = self.app.read(cx).client.clone()
                {
                    self.board = None;
                    let router = self.app.read(cx).router.clone();
                    return crate::worktree_setup::WorktreeSetup::keyed(
                        &client,
                        Some(router),
                        p,
                        window,
                        cx,
                    )
                    .into_any_element();
                }
                let kind = BoardKind::Project {
                    host_id: p.host_id.to_string(),
                    project_id: p.id.clone(),
                };
                self.board_for(kind, window, cx).into_any_element()
            }
            Route::Group { host_id, group } => {
                let has = board
                    .projects
                    .iter()
                    .any(|p| &*p.host_id == host_id && p.group_name.as_deref() == Some(group))
                    || board.tasks.values().any(|t| {
                        &*t.host_id == host_id
                            && model::is_group_task(t)
                            && t.group_name.as_deref() == Some(group)
                    });
                if !has {
                    self.board = None;
                    return words("Group not found.".into());
                }
                let kind = BoardKind::Group {
                    host_id: host_id.clone(),
                    name: group.clone(),
                };
                self.board_for(kind, window, cx).into_any_element()
            }
            // G5.4: the Analytics page.
            Route::Analytics { profile } => {
                self.board = None;
                let page = match &self.analytics {
                    Some(p) => p.clone(),
                    None => {
                        let (app, p) = (self.app.clone(), profile.clone());
                        let drawn = self.on_drawn.take();
                        let page = cx.new(|cx| {
                            let mut page = crate::analytics::Analytics::new(app, p, cx);
                            if let Some(f) = drawn {
                                page.on_drawn(f);
                            }
                            page
                        });
                        self.analytics = Some(page.clone());
                        page
                    }
                };
                page.update(cx, |p, cx| p.set_profile(profile.clone(), cx));
                page.into_any_element()
            }
            // G3.7: the profile's assistant, full width.
            Route::Assistant { profile } if self.app.read(cx).client.is_some() => {
                self.board = None;
                let app = self.app.read(cx);
                let (client, router, store) = (
                    app.client.clone().expect("a client"),
                    app.router.clone(),
                    app.store.clone(),
                );
                let drawn = self.on_drawn.take();
                crate::assistant::page(client, router, store, profile, drawn, window, cx)
                    .into_any_element()
            }
            Route::Settings { .. } | Route::ProjectSettings { .. } | Route::Host { .. }
                if self.app.read(cx).client.is_some() =>
            {
                self.board = None;
                self.settings_page(route, window, cx).into_any_element()
            }
            // G4.3: the Learn pages and a subject's page.
            Route::Learn { .. } | Route::ProfileLearn { .. }
                if self.app.read(cx).client.is_some() =>
            {
                self.board = None;
                self.learn_page(route, cx)
            }
            // HE-148: a project's generated images.
            Route::Images { project_id } if self.app.read(cx).client.is_some() => {
                self.board = None;
                self.gallery_page(project_id, cx).into_any_element()
            }
            // G5.5: a plugin's page.
            Route::Plugin { .. } if self.app.read(cx).client.is_some() => {
                self.board = None;
                let page = match &self.plugin_page {
                    Some(p) => p.clone(),
                    None => {
                        let (app, drawn) = (self.app.clone(), self.on_drawn.take());
                        let page = cx.new(|cx| {
                            let mut p = crate::plugins::PluginPage::new(app, cx);
                            if let Some(f) = drawn {
                                p.on_drawn(f);
                            }
                            p
                        });
                        self.plugin_page = Some(page.clone());
                        page
                    }
                };
                page.into_any_element()
            }
            // G5.5: the guide (docs/guide).
            Route::Guide { page } => {
                self.board = None;
                let guide = match &self.guide {
                    Some(g) => g.clone(),
                    None => {
                        let app = self.app.clone();
                        let g = cx.new(|cx| crate::guide::GuidePage::new(app, page.clone(), cx));
                        self.guide = Some(g.clone());
                        g
                    }
                };
                guide.update(cx, |g, cx| g.set_page(page.clone(), cx));
                guide.into_any_element()
            }
            // A task's own page that stays one (`TaskPage`): a task no list has (a routine's thread), read with
            // `tasks.get`; the others move beside their boards (`settle_route`).
            Route::Task { task_id } if self.app.read(cx).client.is_some() => {
                self.board = None;
                let app = self.app.read(cx);
                let (client, router, store) = (
                    app.client.clone().expect("a client"),
                    app.router.clone(),
                    app.store.clone(),
                );
                let id = task_id.clone();
                window
                    .use_keyed_state(
                        gpui::SharedString::from(format!("task-page:{task_id}")),
                        cx,
                        move |window, cx| {
                            crate::task::TaskView::new(
                                client,
                                Some(router),
                                Some(store),
                                id,
                                crate::task::Mode::Page,
                                window,
                                cx,
                            )
                        },
                    )
                    .into_any_element()
            }
            other => {
                self.board = None;
                stub_page(other, &board).into_any_element()
            }
        }
    }

    /// G4.3: the Learn page or the subject's page `route` shows, made when the route first is one; it is given the
    /// page's `on_drawn`, to call once its reads have answered.
    fn learn_page(&mut self, route: &Route, cx: &mut Context<Self>) -> AnyElement {
        use crate::learning::{LearnPage, Of, subject::SubjectPage};
        let app = self.app.clone();
        let client = app.read(cx).client.clone().expect("a client");
        let of = match route {
            Route::Learn {
                project_id,
                subject: None,
                ..
            } => Some(Of::Project(project_id.clone())),
            Route::ProfileLearn {
                profile,
                subject: None,
                ..
            } => Some(Of::Profile(profile.clone())),
            _ => None,
        };
        match of {
            Some(of) => {
                if let Some(LearnView::Page(p)) = &self.learn {
                    p.update(cx, |p, cx| p.set_of(of, cx));
                    return p.clone().into_any_element();
                }
                let drawn = self.on_drawn.take();
                let p = cx.new(|cx| {
                    let mut p = LearnPage::new(app, client, of, cx);
                    if let Some(f) = drawn {
                        p.on_drawn(f);
                    }
                    p
                });
                self.learn = Some(LearnView::Page(p.clone()));
                p.into_any_element()
            }
            None => {
                if let Some(LearnView::Subject(p)) = &self.learn {
                    p.update(cx, |p, cx| p.set_route(route, cx));
                    return p.clone().into_any_element();
                }
                let drawn = self.on_drawn.take();
                let p = cx.new(|cx| {
                    let mut p = SubjectPage::new(app, client, route, cx);
                    if let Some(f) = drawn {
                        p.on_drawn(f);
                    }
                    p
                });
                self.learn = Some(LearnView::Subject(p.clone()));
                p.into_any_element()
            }
        }
    }

    /// HE-148: project `project_id`'s gallery, made when the route first is its; it is given the page's `on_drawn`.
    fn gallery_page(
        &mut self,
        project_id: &str,
        cx: &mut Context<Self>,
    ) -> Entity<crate::images::gallery::GalleryPage> {
        let kept = self.gallery.as_ref();
        if let Some(p) = kept.filter(|p| p.read(cx).project_id() == project_id) {
            return p.clone();
        }
        let app = self.app.clone();
        let client = app.read(cx).client.clone().expect("a client");
        let drawn = self.on_drawn.take();
        let page = cx.new(|cx| {
            let mut p =
                crate::images::gallery::GalleryPage::new(app, client, project_id.to_owned(), cx);
            if let Some(f) = drawn {
                p.on_drawn(f);
            }
            p
        });
        self.gallery = Some(page.clone());
        page
    }

    /// The settings page for `route` (one of [`crate::settings::View::of`]'s), made when the route first is one, and
    /// again for another host's or project's; it is given the page's `on_drawn`, to call once its reads have answered.
    fn settings_page(
        &mut self,
        route: &Route,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<crate::settings::SettingsPage> {
        let view = crate::settings::View::of(route).expect("a settings route");
        let kept = self.settings.as_ref();
        if let Some(p) = kept.filter(|p| p.read(cx).view().same_page(&view)) {
            if *p.read(cx).view() != view {
                p.update(cx, |p, cx| p.show(view, cx));
            }
            return p.clone();
        }
        self.leave_settings(window);
        let app = self.app.read(cx);
        let (client, router, store) = (
            app.client.clone().expect("a client"),
            app.router.clone(),
            app.store.clone(),
        );
        let drawn = self.on_drawn.take();
        let p = cx.new(|cx| {
            let mut p =
                crate::settings::SettingsPage::new(client, Some(router), Some(store), view, cx);
            if let Some(f) = drawn {
                p.on_drawn(f);
            }
            p
        });
        self.settings = Some(p.clone());
        p
    }

    /// Lets the settings page go once this frame is drawn: a field that saves as it loses the focus hears of it only
    /// then, and the click that left the page is what took the focus.
    fn leave_settings(&mut self, window: &mut Window) {
        if let Some(page) = self.settings.take() {
            window.on_next_frame(move |_, _| drop(page));
        }
    }

    /// App.tsx's moves: home is the active profile's board; a task's own page moves beside its board.
    fn settle_route(&mut self, route: &Route, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let board = &app.board;
        if !board.loaded {
            return;
        }
        let to = match route {
            Route::Home => huntaway_client::page::active_for(board, &app.store, route)
                .map(|p| route::href(&Route::Profile { profile: p })),
            Route::Task { task_id } => board.tasks.get(task_id).and_then(|t| {
                let profile = model::profile_of(board, &t.host_id, &t.profile_id);
                if model::is_assistant(t) {
                    profile.map(|p| route::href(&Route::Assistant { profile: p }))
                } else if model::is_assistants(t) {
                    None
                } else if let Some(subject) = t
                    .learning_subject_id
                    .clone()
                    .flatten()
                    .filter(|_| model::is_learning_thread(t))
                {
                    // A learning thread's own link opens its subject's page.
                    Some(route::href(&match &t.project_id {
                        Some(p) => Route::Learn {
                            project_id: p.clone(),
                            subject: Some(subject),
                            guide: None,
                        },
                        None => Route::ProfileLearn {
                            profile: profile.unwrap_or_default(),
                            subject: Some(subject),
                            guide: None,
                        },
                    }))
                } else if model::is_group_task(t) {
                    t.group_name.as_ref().map(|g| {
                        route::panel_url(
                            &route::href(&Route::Group {
                                host_id: t.host_id.to_string(),
                                group: g.clone(),
                            }),
                            Some(&route::Panel {
                                task_id: t.id.clone(),
                                expanded: true,
                                compare: false,
                            }),
                        )
                    })
                } else if let Some(p) = &t.project_id {
                    Some(route::board_task_url(p, &t.id))
                } else if t.kind == huntaway_protocol::domain::TaskKind::Task {
                    profile.map(|p| {
                        route::panel_url(
                            &route::href(&Route::Profile { profile: p }),
                            Some(&route::Panel {
                                task_id: t.id.clone(),
                                expanded: true,
                                compare: false,
                            }),
                        )
                    })
                } else {
                    None
                }
            }),
            _ => None,
        };
        if let Some(url) = to {
            app.router.navigate(&url, true);
            cx.notify();
        }
    }
}

/// G4.3's pages, kept while the route stays on one.
enum LearnView {
    Page(Entity<crate::learning::LearnPage>),
    Subject(Entity<crate::learning::subject::SubjectPage>),
}

/// A page later tasks port (settings, plugins' pages, a task's own page… on a fixture's board): its name.
fn stub_page(route: &Route, board: &huntaway_client::board::Board) -> impl IntoElement {
    let (title, task): (String, &str) = match route {
        // A fixture's board, with no client to read the settings with.
        Route::Settings { tab } => (
            format!(
                "Settings{}",
                tab.as_ref().map(|t| format!(" · {t}")).unwrap_or_default()
            ),
            "G5",
        ),
        Route::ProjectSettings { .. } => ("Project settings".into(), "G5.2"),
        Route::Host { .. } => ("Host".into(), "G5.1"),
        Route::Plugin { plugin, .. } => (plugin.to_string(), "G5.5"),
        Route::Assistant { profile } => (format!("{profile}'s assistant"), "G3"),
        Route::Learn { .. } | Route::ProfileLearn { .. } => ("Learn".into(), "G4.3"),
        Route::Images { .. } => ("Images".into(), "G4.3"),
        Route::Task { task_id } => (
            board
                .tasks
                .get(task_id)
                .map_or_else(|| "Task".to_string(), |t| format!("{} {}", t.key, t.title)),
            "G3.1",
        ),
        _ => (String::new(), ""),
    };
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(48.))
                .px(px(20.))
                .border_b_1()
                .border_color(theme::line())
                .child(text(14., 21.).semibold().child(huntaway_a11y::text(title)))
                .children(window_controls::bar_end(20.)),
        )
        .child(
            div()
                .p(px(32.))
                .text_size(px(13.))
                .text_color(theme::muted())
                .child(huntaway_a11y::text(format!(
                    "This page comes with {task} of the port."
                ))),
        )
}

/// The task open over a board (G3.1's `TaskPanel`/`TaskModal`): until then, its key and title, and closing it.
fn task_placeholder(app: &Entity<AppState>, task_id: &str, cx: &App) -> impl IntoElement {
    let a = app.read(cx);
    let task = a.board.tasks.get(task_id).cloned();
    let title = task
        .as_ref()
        .map_or_else(|| "Task not found".to_string(), |t| t.title.clone());
    let key = task.as_ref().map_or_else(String::new, |t| t.key.clone());
    let close = {
        let app = app.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            app.read(cx).router.close_task(false);
            app.update(cx, |_, cx| cx.notify());
        }
    };
    let backdrop_close = close.clone();
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(backdrop("task-backdrop").on_click(backdrop_close))
        .child(
            div()
                .id("task-panel")
                .occlude()
                .relative()
                .flex()
                .flex_col()
                .w(gpui::relative(0.8))
                .max_w(px(1100.))
                .h(gpui::relative(0.85))
                .rounded(px(12.))
                .border_1()
                .border_color(theme::line())
                .bg(theme::panel())
                .shadow(theme::shadow_2xl(0.5))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .h(px(48.))
                        .px(px(20.))
                        .border_b_1()
                        .border_color(theme::line())
                        .child(
                            text(11.5, 17.25)
                                .font_family(theme::MONO)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(key)),
                        )
                        .child(
                            text(14., 21.)
                                .semibold()
                                .truncate()
                                .child(huntaway_a11y::text(title)),
                        )
                        .child(
                            div().ml_auto().child(
                                IconButton::new("close-task", Icon::X, 16.)
                                    .title("Close")
                                    .on_click(close),
                            ),
                        ),
                )
                .child(
                    div()
                        .p(px(32.))
                        .text_size(px(13.))
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(
                            "The task view comes with G3.1 of the port.",
                        )),
                ),
        )
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = huntaway_widgets::narrow(window);
        if self.app.read(cx).narrow != narrow {
            self.app.update(cx, |a, _| {
                a.narrow = narrow;
                if !narrow {
                    a.drawer_open = false;
                }
            });
        }
        // The page's keys work wherever its focus went: a press that left nothing focused (what had it went with the
        // page it was on, a menu closed) gives it back to the page, as a browser's does to its document.
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let route = self.app.read(cx).route();
        self.settle_route(&route, cx);
        let route = self.app.read(cx).route();
        let app = self.app.read(cx);
        // The board takes on the active profile's tint (HA-397), once this frame is drawn: it draws every window again.
        let tint = huntaway_client::page::active_for(&app.board, &app.store, &route)
            .and_then(|name| crate::tint::profile_tint(&app.board, &name));
        if let Some(t) = tint
            && self.tint.as_ref() != Some(&t)
        {
            self.tint = Some(t.clone());
            let store = app.store.clone();
            cx.defer(move |cx| crate::tint::show_profile(t, &store, cx));
        }
        let app = self.app.read(cx);
        // HE-64: the page open is where the active profile was last, once it's known whose it is.
        if let Some(active) = huntaway_client::page::active_for(&app.board, &app.store, &route)
            && huntaway_client::page::is_place(&app.board, &route, &active)
        {
            let url = route::without_modal(&app.router.location.with(route::Location::url));
            let place = (active, url);
            if self.kept_place.as_ref() != Some(&place) {
                huntaway_client::page::save_place(&app.store, &place.0, &place.1);
                self.kept_place = Some(place);
            }
        } else {
            self.kept_place = None;
        }
        let board = app.board.clone();
        let error = app.error.clone();
        let drawer_open = app.drawer_open;
        let panel = app.router.panel().filter(|_| route::has_panel(&route));
        let compare_id = panel
            .as_ref()
            .filter(|p| p.compare)
            .map(|p| p.task_id.clone());
        let panel = panel.map(|p| p.task_id);
        let root = page(div())
            .id("shell")
            .track_focus(&self.focus)
            .key_context("Shell")
            .on_key_down(cx.listener(Self::on_key))
            // The page's selected text: dropped by a press, copied by the keys when no field has them.
            .capture_any_mouse_down(huntaway_markdown::select::on_press)
            .on_action(huntaway_markdown::select::on_copy)
            .on_action(huntaway_markdown::select::on_select_all)
            // Escape closes the drawer before anything under it takes the key (`useDrawer`'s).
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && s.app.read(cx).drawer_open {
                    cx.stop_propagation();
                    s.app.update(cx, |a, cx| {
                        a.drawer_open = false;
                        cx.notify();
                    });
                }
            }))
            .size_full()
            .bg(theme::bg())
            .text_color(theme::fg());
        // While the board first loads: a word, rather than a blank page (`BoardLoading`); or why it couldn't.
        if !board.loaded {
            return root
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_size(px(13.))
                .text_color(if error.is_some() {
                    theme::tw::amber_300()
                } else {
                    theme::muted()
                })
                .when(error.is_none(), |d| {
                    d.child(icon(Icon::Loader2, 14., theme::accent()))
                })
                .child(error.unwrap_or_else(|| "Loading the board…".into()))
                .child(window_controls::strip())
                .into_any_element();
        }
        let settings_route = (crate::settings::View::of(&route).is_some()
            || crate::assistant::route_profile(&route).is_some())
            && self.app.read(cx).client.is_some();
        let plugin_route =
            matches!(route, Route::Plugin { .. }) && self.app.read(cx).client.is_some();
        let learn_route = matches!(route, Route::Learn { .. } | Route::ProfileLearn { .. })
            && self.app.read(cx).client.is_some();
        if !plugin_route {
            self.plugin_page = None;
        }
        if !learn_route {
            self.learn = None;
        }
        let images_route =
            matches!(route, Route::Images { .. }) && self.app.read(cx).client.is_some();
        if !images_route {
            self.gallery = None;
        }
        if !matches!(route, Route::Guide { .. }) {
            self.guide = None;
        }
        if crate::settings::View::of(&route).is_none() {
            self.leave_settings(window);
        }
        if !matches!(route, Route::Analytics { .. }) {
            self.analytics = None;
        }
        if !settings_route
            && !plugin_route
            && !learn_route
            && !images_route
            && !matches!(route, Route::Analytics { .. })
            && let Some(drawn) = self.on_drawn.take()
        {
            window.on_next_frame(move |_, _| drawn());
        }
        // A board with none of its own (App.tsx): the settings (where hosts that have some are linked), else the
        // welcome page with its first profile's form.
        if board.profiles.is_empty() {
            let Some(client) = self.app.read(cx).client.clone() else {
                return root
                    .child(
                        div()
                            .p(px(32.))
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text("No profiles yet.")),
                    )
                    .into_any_element();
            };
            if matches!(route, Route::Settings { .. }) {
                let page = self.settings_page(&route, window, cx);
                return root.child(page).into_any_element();
            }
            self.leave_settings(window);
            let page = match &self.onboarding {
                Some(p) => p.clone(),
                None => {
                    let store = self.app.read(cx).store.clone();
                    let p = cx.new(|cx| {
                        crate::settings::SettingsPage::new(
                            client,
                            None,
                            Some(store),
                            crate::settings::View::Onboarding,
                            cx,
                        )
                    });
                    self.onboarding = Some(p.clone());
                    p
                }
            };
            return root
                .child(page)
                .child(window_controls::strip())
                .into_any_element();
        }
        self.onboarding = None;
        let page_el = self.page(&route, window, cx);
        let app_entity = self.app.clone();
        // The compare view over everything: what says the page is drawn waits for it instead of the task panel it covers.
        let compare = self.compare_view(compare_id, cx);
        // G3.1 hook: the task view over the page; a fixture's board, with no client, has a placeholder.
        let task_panel = self.task_panel(narrow, cx).filter(|_| compare.is_none());
        let panel = panel.filter(|_| task_panel.is_none() && compare.is_none());
        // A rehearsal (a read-only copy of an imported board) says so above everything.
        let rehearsal = {
            let app = self.app.read(cx);
            app.client.as_ref().and_then(|c| {
                let session = c.session_view(app.board.local_host_id.as_deref()?);
                crate::notices::rehearsal_banner(&session)
            })
        };
        root.flex()
            .flex_col()
            .children(rehearsal)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(!narrow, |d| d.child(self.sidebar.clone()))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(div().flex().flex_col().size_full().min_w_0().child(page_el))
                            .when_some(panel, |d, id| {
                                d.child(task_placeholder(&self.app, &id, cx))
                            }),
                    )
                    // The drawer over the page, after it so it's drawn on top.
                    .when(narrow && drawer_open, |d| {
                        let w = (f32::from(window.viewport_size().width) * 0.85).min(300.);
                        let app = app_entity.clone();
                        d.child(backdrop("drawer-backdrop").on_click(move |_, _, cx| {
                            app.update(cx, |a, cx| {
                                a.drawer_open = false;
                                cx.notify();
                            })
                        }))
                        .child(
                            div()
                                .occlude()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left_0()
                                .w(px(w))
                                .shadow(theme::shadow_2xl(0.5))
                                .child(self.drawer.clone()),
                        )
                    }),
            )
            .children(task_panel)
            .children(compare)
            // The Add project dialog (settings/NewProjectModal.tsx), over everything.
            .children(crate::new_project::dialog())
            // An Asana task being picked (task/ExternalLinks.tsx's AsanaPicker), over everything.
            .children(crate::asana::picker())
            // A picture at full size (task/Attachments.tsx's Lightbox), over everything.
            .children(crate::images::lightbox::shown())
            // A request that failed with nobody to catch it (layout/UnhandledErrors.tsx), over the dialogs.
            .children(crate::notices::unhandled_errors(cx))
            .into_any_element()
    }
}

impl Shell {
    /// The compare view of `task_id`, made once there's a client (and again for another task).
    fn compare_view(
        &mut self,
        task_id: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::changes::compare::CompareView>> {
        let Some(task_id) = task_id else {
            self.compare = None;
            return None;
        };
        let app = self.app.read(cx);
        let client = app.client.clone()?;
        if self
            .compare
            .as_ref()
            .is_none_or(|c| c.read(cx).task_id() != task_id)
        {
            let (router, store) = (app.router.clone(), app.store.clone());
            let drawn = self.panel_drawn.take();
            self.compare = Some(cx.new(|cx| {
                let mut c = crate::changes::compare::CompareView::new(
                    client,
                    router,
                    Some(store),
                    task_id,
                    cx,
                );
                if let Some(f) = drawn {
                    c.on_drawn(f);
                }
                c
            }));
        }
        self.compare.clone()
    }
}
