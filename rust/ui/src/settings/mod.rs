//! Settings in GPUI (HE-141, G5.1 and G5.2 of docs/plan/rust/04-milestones.md): the page of apps/web's
//! components/settings/Settings.tsx, its tabs down the side in their groups and the open one beside them, a host's page
//! (HostPage.tsx) and a project's settings (project/ProjectSettings.tsx).
//!
//! [`SettingsPage`] is one entity for all three ([`View`]): it reads the board from huntaway-client (`client.board()`,
//! followed, so a change anywhere draws it again), the reads that aren't on the board through `client.query` (held while
//! a panel shows them, [`SettingsPage::query`]), and changes through `client.mutate`, whose events put the change on
//! the board. Each panel is a module with an `impl SettingsPage` block of its own; what they share is in [`parts`].
//!
//! The shell opens it for the routes [`View::of`] takes (`/settings[/<tab>]`, `/hosts/<id>`, `/p/<id>/settings[/<tab>]`)
//! with [`SettingsPage::new`]; rust/web's `?page=settings&tab=<tab>` draws it beside the board's sidebar ([`page`]) until
//! the shell does.

use std::collections::HashMap;
use std::rc::Rc;

use futures::StreamExt;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Render,
    SharedString, Styled, Task, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::Board;
use huntaway_client::query::{Query, QueryOptions, QueryState};
use huntaway_client::route::{Route, Router, href};
use huntaway_client::storage::Store;
use huntaway_editor::TextInput;
use huntaway_widgets::controls::MenuButton;
use huntaway_widgets::modal::ConfirmModal;
use huntaway_widgets::text::{TextStyles, sized_text};
use huntaway_widgets::theme::{self, white};
use huntaway_widgets::{Icon, icon};
use serde_json::Value;

mod archived;
mod assistant;
mod configs;
mod experiments;
mod host_page;
mod hosts;
mod network;
mod notifications;
pub mod page;
pub mod parts;
mod plugins;
mod profiles;
mod project;
mod server;
mod shortcuts;
mod telemetry;
mod tools;
mod voice;

pub use page::open;

/// What the page shows: the board's settings at a tab, a host's page, or a project's settings at a tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Settings {
        tab: Option<String>,
    },
    Host {
        host_id: String,
    },
    Project {
        project_id: String,
        tab: Option<String>,
    },
}

impl View {
    /// The view of a route, for the routes this page draws.
    pub fn of(route: &Route) -> Option<View> {
        match route {
            Route::Settings { tab } => Some(View::Settings { tab: tab.clone() }),
            Route::Host { host_id } => Some(View::Host {
                host_id: host_id.clone(),
            }),
            Route::ProjectSettings { project_id, tab } => Some(View::Project {
                project_id: project_id.clone(),
                tab: tab.clone(),
            }),
            _ => None,
        }
    }

    pub fn route(&self) -> Route {
        match self {
            View::Settings { tab } => Route::Settings { tab: tab.clone() },
            View::Host { host_id } => Route::Host {
                host_id: host_id.clone(),
            },
            View::Project { project_id, tab } => Route::ProjectSettings {
                project_id: project_id.clone(),
                tab: tab.clone(),
            },
        }
    }
}

/// A settings tab (Settings.tsx's `SettingsTab`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Hosts,
    Profiles,
    Archived,
    Configs,
    Tools,
    Plugins,
    Assistant,
    Notifications,
    Shortcuts,
    Voice,
    Server,
    Network,
    Experiments,
}

impl Tab {
    /// The tabs in their groups, down the side.
    pub const GROUPS: [&'static [Tab]; 4] = [
        &[Tab::Hosts, Tab::Profiles, Tab::Archived],
        &[Tab::Configs, Tab::Tools, Tab::Plugins, Tab::Assistant],
        &[Tab::Notifications, Tab::Shortcuts, Tab::Voice],
        &[Tab::Server, Tab::Network, Tab::Experiments],
    ];

    pub fn id(self) -> &'static str {
        match self {
            Tab::Hosts => "hosts",
            Tab::Profiles => "profiles",
            Tab::Archived => "archived",
            Tab::Configs => "configs",
            Tab::Tools => "tools",
            Tab::Plugins => "plugins",
            Tab::Assistant => "assistant",
            Tab::Notifications => "notifications",
            Tab::Shortcuts => "shortcuts",
            Tab::Voice => "voice",
            Tab::Server => "server",
            Tab::Network => "network",
            Tab::Experiments => "experiments",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tab::Hosts => "Hosts",
            Tab::Profiles => "Profiles",
            Tab::Archived => "Archived projects",
            Tab::Configs => "Agent configs",
            Tab::Tools => "Skills and MCP",
            Tab::Plugins => "Plugins",
            Tab::Assistant => "Assistant",
            Tab::Notifications => "Notifications",
            Tab::Shortcuts => "Keyboard shortcuts",
            Tab::Voice => "Voice input",
            Tab::Server => "Server",
            Tab::Network => "Network access",
            Tab::Experiments => "Experiments",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Tab::Hosts => Icon::Network,
            Tab::Profiles => Icon::Users,
            Tab::Archived => Icon::Archive,
            Tab::Configs => Icon::KeyRound,
            Tab::Tools => Icon::Puzzle,
            Tab::Plugins => Icon::Blocks,
            Tab::Assistant => Icon::Bot,
            Tab::Notifications => Icon::Bell,
            Tab::Shortcuts => Icon::Keyboard,
            Tab::Voice => Icon::Mic,
            Tab::Server => Icon::Server,
            Tab::Network => Icon::Wifi,
            Tab::Experiments => Icon::FlaskConical,
        }
    }

    /// Whether the board has what the tab shows: the panels with nothing to show without a host (or profile) for
    /// them have no tab then.
    fn shown(self, board: &Board) -> bool {
        match self {
            Tab::Configs | Tab::Tools => board.hosts.iter().any(|h| parts::can_run_agents(h)),
            Tab::Assistant | Tab::Archived => !board.profiles.is_empty(),
            _ => true,
        }
    }
}

/// A change being made: whether it's running, and why the last one failed.
#[derive(Clone, Debug, Default)]
pub struct Action {
    pub busy: bool,
    pub error: Option<String>,
}

/// A read held while a panel shows it: the query, the frame it was last asked for in, and what follows it.
struct Held {
    query: Query,
    frame: u64,
    _follow: Task<()>,
}

/// A dialog open over the page.
pub enum Dialog {
    Profile(Entity<profiles::ProfileForm>),
    Config(Entity<configs::ConfigForm>),
    SiteSignIns(String),
}

/// The settings page (Settings.tsx), a host's page (HostPage.tsx) or a project's settings (ProjectSettings.tsx).
pub struct SettingsPage {
    pub client: Client,
    pub router: Option<Router>,
    pub store: Option<Store>,
    pub view: View,
    /// The server's address as the page reaches it (`http(s)://host:port`), for the board's URL in Network access.
    pub server_url: Option<String>,
    queries: HashMap<String, Held>,
    frame: u64,
    /// Reads asked for in this frame that have no answer yet.
    pending: usize,
    pub actions: HashMap<String, Action>,
    pub inputs: HashMap<String, Entity<TextInput>>,
    pub dialog: Option<Dialog>,
    pub confirm: Option<Entity<ConfirmModal>>,
    on_drawn: Option<Box<dyn FnOnce()>>,
    /// Each panel's own state, kept while the page is open (as React's would be while the tab is).
    pub local: parts::Local,
    /// The page's own focus: a shortcut's new key is pressed with it.
    pub focus: gpui::FocusHandle,
    /// A dialog to open once the board has loaded (rust/web's `open=profile|config`, for screenshots): the first
    /// profile's or agent config's form.
    pub open_on_load: Option<String>,
    _follow: Task<()>,
}

impl SettingsPage {
    pub fn new(
        client: Client,
        router: Option<Router>,
        store: Option<Store>,
        view: View,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = client.board().clone();
        let location = router.as_ref().map(|r| r.location.clone());
        let follow = cx.spawn(async move |this, cx| {
            let mut changes = match &location {
                Some(l) => futures::stream::select(board.changes(), l.changes()).boxed_local(),
                None => board.changes().boxed_local(),
            };
            while changes.next().await.is_some() {
                let ok = this.update(cx, |page, cx| {
                    // The shell's route moved to another settings page (the back button, a link).
                    if let Some(view) = page.router.as_ref().and_then(|r| View::of(&r.route()))
                        && view != page.view
                    {
                        page.view = view;
                    }
                    cx.notify();
                });
                if ok.is_err() {
                    return;
                }
            }
        });
        Self {
            client,
            router,
            store,
            view,
            server_url: None,
            queries: HashMap::new(),
            frame: 0,
            pending: 0,
            actions: HashMap::new(),
            inputs: HashMap::new(),
            dialog: None,
            confirm: None,
            on_drawn: None,
            local: parts::Local::default(),
            focus: cx.focus_handle(),
            open_on_load: None,
            _follow: follow,
        }
    }

    /// Calls `f` once the page has drawn the board's data and the reads it shows have answered (for screenshots).
    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    /// Shows `view`: in the shell's history when the page follows its route, else in place.
    pub fn go(&mut self, view: View, replace: bool, cx: &mut Context<Self>) {
        if let Some(r) = &self.router
            && View::of(&r.route()).is_some()
        {
            r.navigate(&href(&view.route()), replace);
        }
        self.view = view;
        cx.notify();
    }

    /// `method` on `host` with `payload`, held while panels ask for it in each frame (and let go in the first frame
    /// none does); what it has read so far.
    pub fn query(
        &mut self,
        host: &str,
        method: &str,
        payload: Value,
        options: QueryOptions,
        cx: &mut Context<Self>,
    ) -> QueryState {
        let key = format!(
            "{host}\u{0}{method}\u{0}{payload}\u{0}{:?}",
            options.refresh
        );
        let frame = self.frame;
        let held = self.queries.entry(key).or_insert_with(|| {
            let query = self.client.query(host, method, payload, options);
            let state = query.state.clone();
            let follow = cx.spawn(async move |this, cx| {
                let mut changes = state.changes();
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            });
            Held {
                query,
                frame,
                _follow: follow,
            }
        });
        held.frame = frame;
        let state = held.query.state.get();
        if state.value.is_none() {
            self.pending += 1;
        }
        state
    }

    /// Reads `method` again (a "Search again" or "Check again").
    pub fn refresh(&mut self, host: &str, method: &str) {
        self.client
            .invalidate(host, &[huntaway_client::query::group_of(method)]);
    }

    /// Runs `method` on `host` as the change `name` (its busy state and error under that name); `then` with its answer
    /// once it has run.
    pub fn mutate(
        &mut self,
        name: &str,
        host: &str,
        method: &str,
        payload: Value,
        then: impl FnOnce(&mut Self, Result<Value, String>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let action = self.actions.entry(name.to_string()).or_default();
        action.busy = true;
        action.error = None;
        let (client, host, method, name) = (
            self.client.clone(),
            host.to_string(),
            method.to_string(),
            name.to_string(),
        );
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, &method, payload)
                .await
                .map_err(|e| e.to_string());
            let _ = this.update(cx, |page, cx| {
                let a = page.actions.entry(name).or_default();
                a.busy = false;
                a.error = r.as_ref().err().cloned();
                then(page, r, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn action(&self, name: &str) -> Action {
        self.actions.get(name).cloned().unwrap_or_default()
    }

    /// The single-line input kept under `key`, made with `make` the first time.
    pub fn input(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        make: impl FnOnce(TextInput) -> TextInput,
    ) -> Entity<TextInput> {
        if let Some(e) = self.inputs.get(key) {
            return e.clone();
        }
        let e = cx.new(|cx| {
            let mut input = make(TextInput::new(window, cx));
            // A field shows its value from the start, as a browser's does.
            input.select(huntaway_editor::Selection::caret(0), cx);
            input
        });
        cx.observe(&e, |_, _, cx| cx.notify()).detach();
        self.inputs.insert(key.to_string(), e.clone());
        e
    }

    /// Asks before `run`ning a change (`useConfirm`): `run` gives the call to make, its error shown in the dialog.
    #[allow(clippy::too_many_arguments)]
    pub fn ask(
        &mut self,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        action: impl Into<SharedString>,
        danger: bool,
        host: String,
        method: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let this = cx.entity().downgrade();
        let close = this.clone();
        let modal = cx.new(|_| {
            let m = ConfirmModal::new(
                title,
                vec![body.into()],
                action,
                move |_, cx| {
                    let (client, host, payload) = (client.clone(), host.clone(), payload.clone());
                    cx.spawn(async move |_| {
                        client
                            .mutate(&host, method, payload)
                            .await
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    })
                },
                move |_, cx| {
                    let _ = close.update(cx, |p, cx| {
                        p.confirm = None;
                        cx.notify();
                    });
                },
            );
            if danger { m.danger() } else { m }
        });
        self.confirm = Some(modal);
        cx.notify();
    }

    fn render_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.view.clone() {
            View::Settings { tab } => self.render_settings(tab.as_deref(), window, cx),
            View::Host { host_id } => self.render_host_page(&host_id, window, cx),
            View::Project { project_id, tab } => {
                self.render_project_settings(&project_id, tab.as_deref(), window, cx)
            }
        }
    }

    /// Settings.tsx: the header, and the tabs beside the open one, together in the middle.
    fn render_settings(
        &mut self,
        tab: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let board = self.client.board().get();
        let groups: Vec<Vec<Tab>> = Tab::GROUPS
            .iter()
            .map(|g| {
                g.iter()
                    .copied()
                    .filter(|t| t.shown(&board))
                    .collect::<Vec<_>>()
            })
            .filter(|g: &Vec<Tab>| !g.is_empty())
            .collect();
        let tabs: Vec<Tab> = groups.iter().flatten().copied().collect();
        let Some(current) = tabs
            .iter()
            .copied()
            .find(|t| Some(t.id()) == tab)
            .or(tabs.first().copied())
        else {
            return div().into_any_element();
        };
        let panel = self.render_tab(current, &board, window, cx);
        let narrow = huntaway_widgets::narrow(window);
        let this = cx.entity().downgrade();
        // The tabs: `py-1.5` rows of 13px text (31.5px), 2px apart, a line with 8px above and under it between groups;
        // placed where Chromium snaps them (the column starts on a whole pixel, under the header and the padding).
        let mut items: Vec<(f32, AnyElement)> = Vec::new();
        for (i, group) in groups.iter().enumerate() {
            if i > 0 {
                items.push((
                    if narrow { 31.5 } else { 17. },
                    if narrow {
                        div()
                            .mx(px(6.))
                            .w(px(1.))
                            .h_full()
                            .bg(theme::line())
                            .into_any_element()
                    } else {
                        div()
                            .pt(px(8.))
                            .px(px(10.))
                            .child(div().h(px(1.)).bg(theme::line()))
                            .into_any_element()
                    },
                ));
            }
            for &t in group {
                let active = t == current;
                let this = this.clone();
                let row = div()
                    .id(SharedString::from(format!("settings-tab-{}", t.id())))
                    .role(gpui::Role::Tab)
                    .aria_selected(active)
                    .relative()
                    .size_full()
                    .rounded(px(6.))
                    .text_px(13.)
                    .line_height(px(19.))
                    .map(|d| {
                        if active {
                            d.bg(theme::raised()).text_color(theme::fg())
                        } else {
                            d.text_color(theme::muted())
                                .hover(|s| s.bg(white(0.04)).text_color(theme::fg()))
                        }
                    })
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |p, cx| {
                            p.go(
                                View::Settings {
                                    tab: Some(t.id().to_string()),
                                },
                                true,
                                cx,
                            )
                        });
                    })
                    .child(
                        div()
                            .absolute()
                            .left(px(10.))
                            .top_0()
                            .bottom_0()
                            .flex()
                            .items_center()
                            .child(icon(
                                t.icon(),
                                14.,
                                if active {
                                    theme::accent()
                                } else {
                                    theme::faint()
                                },
                            )),
                    )
                    .child(div().absolute().left(px(32.)).top(px(6.)).child(sized_text(
                        window,
                        t.label(),
                        theme::SANS,
                        13.,
                        FontWeight::NORMAL,
                    )));
                items.push((31.5, row.into_any_element()));
            }
        }
        let nav = if narrow {
            div()
                .id("settings-tabs")
                .flex()
                .flex_none()
                .gap(px(2.))
                .overflow_x_scroll()
                .children(
                    items
                        .into_iter()
                        .map(|(_, el)| div().h(px(31.5)).flex_none().child(el)),
                )
        } else {
            div()
                .id("settings-tabs")
                .flex_none()
                .w(px(192.))
                .child(parts::stack(0., 2., items))
        };
        page_frame(
            window,
            header(window, div().text_px(14.).semibold().child("Settings")),
            div()
                .id("settings-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(
                    div()
                        .mx_auto()
                        .max_w(px(896.))
                        .flex()
                        .map(|d| {
                            if narrow {
                                d.flex_col().gap(px(16.)).p(px(16.))
                            } else {
                                d.gap(px(40.)).p(px(24.))
                            }
                        })
                        .child(nav)
                        .child(
                            div()
                                .id("settings-tab-panel")
                                .role(gpui::Role::TabPanel)
                                .min_w_0()
                                .flex_1()
                                .child(panel),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_tab(
        &mut self,
        tab: Tab,
        board: &Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match tab {
            Tab::Hosts => self.render_hosts(board, window, cx),
            Tab::Profiles => self.render_profiles(board, window, cx),
            Tab::Archived => self.render_archived(board, window, cx),
            Tab::Configs => self.render_configs(board, window, cx),
            Tab::Tools => self.render_tools(board, window, cx),
            Tab::Plugins => self.render_plugins(board, window, cx),
            Tab::Assistant => self.render_assistant(board, window, cx),
            Tab::Notifications => self.render_notifications(window, cx),
            Tab::Shortcuts => self.render_shortcuts(window, cx),
            Tab::Voice => self.render_voice(board, window, cx),
            Tab::Server => self.render_server(board, false, window, cx),
            Tab::Network => self.render_network(board, window, cx),
            Tab::Experiments => self.render_experiments(board, window, cx),
        }
    }
}

/// A page's header bar (`h-12 border-b px-5`), with the narrow layout's menu button first.
pub fn header(window: &Window, title: impl IntoElement) -> gpui::Div {
    let narrow = huntaway_widgets::narrow(window);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .h(px(48.))
        .border_b_1()
        .border_color(theme::line())
        .px(px(if narrow { 12. } else { 20. }))
        .when(narrow, |d| d.child(MenuButton::new(|_, _, _| {})))
        .child(title)
}

/// A page: its header over what scrolls.
fn page_frame(_window: &Window, header: gpui::Div, body: AnyElement) -> AnyElement {
    huntaway_widgets::text::page(div())
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .bg(theme::bg())
        .child(header)
        .child(body)
        .into_any_element()
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.frame += 1;
        self.pending = 0;
        let board = self.client.board().get();
        // rust/web's `host=local` and `project=first` (ids differ between servers): this board's own host, and its first
        // profile's first project.
        if board.loaded {
            match &mut self.view {
                View::Host { host_id } if host_id == "local" => {
                    if let Some(id) = board.local_host_id.clone() {
                        *host_id = id;
                        cx.notify();
                    }
                }
                View::Project { project_id, .. } if project_id == "first" => {
                    let profile = board
                        .profiles
                        .first()
                        .map(|p| (p.host_id.clone(), p.id.clone()));
                    if let Some(p) = board.projects.iter().find(|p| {
                        profile
                            .as_ref()
                            .is_some_and(|(h, id)| *h == p.host_id && *id == p.profile_id)
                    }) {
                        *project_id = p.id.clone();
                        cx.notify();
                    }
                }
                _ => {}
            }
        }
        if board.loaded
            && let Some(what) = self.open_on_load.take()
        {
            match what.as_str() {
                "profile" => {
                    if let Some(p) = board.profiles.first() {
                        self.open_profile_form(
                            p.host_id.to_string(),
                            Some((*p.item).clone()),
                            None,
                            window,
                            cx,
                        );
                    }
                }
                "config" => {
                    if let Some(c) = board.claude_configs.first() {
                        self.open_config_form(
                            c.host_id.to_string(),
                            Some((*c.item).clone()),
                            None,
                            window,
                            cx,
                        );
                    }
                }
                _ => {}
            }
        }
        let body = self.render_view(window, cx);
        // The reads no panel asked for in this frame are let go.
        let frame = self.frame;
        self.queries.retain(|_, h| h.frame == frame);
        if board.loaded
            && self.pending == 0
            && let Some(f) = self.on_drawn.take()
        {
            window.on_next_frame(move |_, _| f());
        }
        let dialog = match &self.dialog {
            Some(Dialog::Profile(e)) => Some(e.clone().into_any_element()),
            Some(Dialog::Config(e)) => Some(e.clone().into_any_element()),
            Some(Dialog::SiteSignIns(_)) => None,
            None => None,
        };
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|p, e: &gpui::KeyDownEvent, _, cx| p.shortcut_key_down(e, cx)))
            .child(body)
            .children(dialog)
            .children(self.confirm.clone())
    }
}

/// Opens a settings page in `cx`'s window as an entity (for a shell).
pub fn new_page(
    client: Client,
    router: Option<Router>,
    store: Option<Store>,
    view: View,
    cx: &mut App,
) -> Entity<SettingsPage> {
    cx.new(|cx| SettingsPage::new(client, router, store, view, cx))
}

/// Keeps `Rc` in use for the panels' callbacks.
pub type Shared<T> = Rc<T>;
