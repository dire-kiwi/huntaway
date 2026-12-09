//! Settings in GPUI (HE-141, G5.1 and G5.2 of docs/plan/rust/04-milestones.md): the page of apps/web's
//! components/settings/Settings.tsx, its tabs down the side in their groups and the open one beside them, a host's page
//! (HostPage.tsx) and a project's settings (project/ProjectSettings.tsx).
//!
//! [`SettingsPage`] is one entity for all three ([`View`]): it reads the board from huntaway-client (`client.board()`,
//! followed, so a change anywhere draws it again), the reads that aren't on the board through `client.query` (held while
//! a panel shows them, [`SettingsPage::query`]), and changes through `client.mutate`, whose events put the change on
//! the board. Each panel is a module with an `impl SettingsPage` block of its own; what they share is in [`parts`].
//!
//! The shell (shell.rs) opens it for the routes [`View::of`] takes (`/settings[/<tab>]`, `/hosts/<id>`,
//! `/p/<id>/settings[/<tab>]`) with [`SettingsPage::new`], beside its sidebar.

use huntaway_a11y::A11yExt as _;
use std::collections::HashMap;

use futures::StreamExt;
use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Render,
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
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, icon};
use serde_json::Value;

mod archived;
pub(crate) mod assistant;
mod configs;
mod copy_login;
mod experiments;
pub use experiments::offer_old_ui; // G6.3
mod host_page;
pub(crate) mod host_service;
pub(crate) mod host_update;
mod hosts;
mod hosts_add;
mod network;
pub mod notifications;
pub mod parts;
mod plugins;
mod profile_form;
mod profile_pickers;
mod profiles;
mod releases;
pub use releases::{ShellUpdater, set_shell_updater};
mod project;
mod project_tools;
mod reviewers;
mod server;
mod shortcuts;
mod telemetry;
mod tool_editors;
mod tools;
pub(crate) mod voice;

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
    /// A board with no profiles yet (Onboarding.tsx): the welcome page, at any route but the settings'.
    Onboarding,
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
            View::Onboarding => Route::Settings { tab: None },
        }
    }

    /// Whether one [`SettingsPage`] shows both: the settings, or one host's or one project's page, at any tab. Another
    /// host or project has a page of its own (App.tsx's `key`s), so that nothing typed for one, read of it or answered
    /// for it late shows (or is saved) on another.
    pub fn same_page(&self, other: &View) -> bool {
        match (self, other) {
            (View::Settings { .. }, View::Settings { .. })
            | (View::Onboarding, View::Onboarding) => true,
            (View::Host { host_id: a }, View::Host { host_id: b }) => a == b,
            (View::Project { project_id: a, .. }, View::Project { project_id: b, .. }) => a == b,
            _ => false,
        }
    }

    /// Whether both are the same tab of the same page (the first, when the route names none).
    fn same_tab(&self, other: &View) -> bool {
        fn tab(v: &View) -> &str {
            match v {
                View::Settings { tab } => tab.as_deref().unwrap_or(Tab::Hosts.id()),
                View::Project { tab, .. } => tab.as_deref().unwrap_or("general"),
                View::Host { .. } | View::Onboarding => "",
            }
        }
        self.same_page(other) && tab(self) == tab(other)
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

/// The change that saves a project's settings, which its tabs share.
const PROJECT_SAVE: &str = "project-save";

/// A read held while a panel shows it: the query, the frame it was last asked for in, and what follows it.
struct Held {
    query: Query,
    frame: u64,
    _follow: Task<()>,
}

/// A dialog open over the page.
pub enum Dialog {
    Profile(Entity<profile_form::ProfileForm>),
    Config(Entity<configs::ConfigForm>),
    /// R7.2: Skills and MCP's dialogs.
    Skill(Entity<tool_editors::SkillForm>),
    Server(Entity<tool_editors::ServerForm>),
    Source(Entity<tool_editors::SourceForm>),
    /// G5.5: a profile's site sign-ins (SiteSignIns.tsx).
    SiteSignIns(Entity<crate::spaces::sign_ins::SiteSignIns>),
    /// Settings → Hosts' Add host and Connect from elsewhere (hosts/AddHost.tsx).
    AddHost(Entity<hosts_add::AddHostForm>),
    Join(Entity<hosts_add::JoinForm>),
    /// Copy login (hosts/CopyLoginModal.tsx).
    CopyLogin(Entity<copy_login::CopyLoginForm>),
    /// Rebuild & restart, Update, Roll back (server/RestartModal.tsx).
    Restart(Entity<crate::restart::RestartDialog>),
}

/// The settings page (Settings.tsx), a host's page (HostPage.tsx) or a project's settings (ProjectSettings.tsx).
pub struct SettingsPage {
    pub client: Client,
    pub router: Option<Router>,
    pub store: Option<Store>,
    view: View,
    /// How many times it has gone to another tab: a change's answer is for the tab it was made on.
    tabs_shown: u64,
    queries: HashMap<String, Held>,
    frame: u64,
    /// Reads asked for in this frame that have no answer yet.
    pending: usize,
    pub actions: HashMap<String, Action>,
    pub inputs: HashMap<String, Entity<TextInput>>,
    /// The fields of the tab left, kept until the frame after has drawn: one that saves as it loses the focus hears of
    /// it only then.
    left: Option<(u64, HashMap<String, Entity<TextInput>>)>,
    pub dialog: Option<Dialog>,
    pub confirm: Option<Entity<ConfirmModal>>,
    on_drawn: Option<Box<dyn FnOnce()>>,
    /// Each panel's own state, kept while its tab is open (as React's is).
    pub local: parts::Local,
    /// The page's own focus: a shortcut's new key is pressed with it.
    pub focus: gpui::FocusHandle,
    /// G5.5: the plugins' sections of Settings → Plugins, each a page of the plugin's in a frame.
    pub plugin_frames: crate::plugins::PluginFrames,
    /// The welcome page's profile form, on the host it makes the profile on.
    pub onboarding: Option<(String, Entity<profile_form::ProfileForm>)>,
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
                    // The shell's route moved to another tab (the back button, a link); for another page, the shell
                    // makes one.
                    if let Some(view) = page.router.as_ref().and_then(|r| View::of(&r.route()))
                        && view.same_page(&page.view)
                    {
                        page.show(view, cx);
                    }
                    cx.notify();
                });
                if ok.is_err() {
                    return;
                }
            }
        });
        let plugin_frames = crate::plugins::PluginFrames::new(
            client.clone(),
            router.clone(),
            |p: &mut SettingsPage| &mut p.plugin_frames,
            cx,
        );
        Self {
            plugin_frames,
            client,
            router,
            store,
            view,
            tabs_shown: 0,
            queries: HashMap::new(),
            frame: 0,
            pending: 0,
            actions: HashMap::new(),
            inputs: HashMap::new(),
            left: None,
            dialog: None,
            confirm: None,
            on_drawn: None,
            local: parts::Local::default(),
            onboarding: None,
            focus: cx.focus_handle(),
            _follow: follow,
        }
    }

    /// Calls `f` once the page has drawn the board's data and the reads it shows have answered (for screenshots).
    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    /// Goes to `view`: in the shell's history when the page follows its route (the shell makes another page for another
    /// host or project), else in place.
    pub fn go(&mut self, view: View, replace: bool, cx: &mut Context<Self>) {
        if let Some(r) = &self.router
            && View::of(&r.route()).is_some()
        {
            r.navigate(&href(&view.route()), replace);
            if !view.same_page(&self.view) {
                return;
            }
        }
        self.show(view, cx);
    }

    /// Shows `view` on this page. Another tab starts afresh, as React's panels are made again: what the one before held
    /// goes, but for what a project's tabs share (its unsaved changes, and their save).
    pub fn show(&mut self, view: View, cx: &mut Context<Self>) {
        if view == self.view {
            return;
        }
        if !view.same_tab(&self.view) {
            let kept = view.same_page(&self.view).then(|| {
                (
                    std::mem::take(&mut self.local.project),
                    self.actions.remove_entry(PROJECT_SAVE),
                )
            });
            self.tabs_shown += 1;
            self.local = parts::Local::default();
            self.actions.clear();
            self.left = Some((self.frame + 1, std::mem::take(&mut self.inputs)));
            self.dialog = None;
            self.confirm = None;
            if let Some((project, save)) = kept {
                self.local.project = project;
                self.actions.extend(save);
            }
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

    /// Draws the page again after this frame, from a panel that learnt as it drew that it should have drawn otherwise (a
    /// read to poll faster from now on): a `notify` while it draws is dropped.
    pub fn draw_again(&self, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = this.update(cx, |_, cx| cx.notify());
        });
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
        // Sent now (the client sends a change as it's asked for), as the React page's is.
        let call = client.mutate(&host, &method, payload);
        let shown = self.tabs_shown;
        cx.spawn(async move |this, cx| {
            let r = call.await.map_err(|e| e.to_string());
            let _ = this.update(cx, |page, cx| {
                // Its tab was left: there's nothing of it to change any more.
                if page.tabs_shown != shown && name != PROJECT_SAVE {
                    return;
                }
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
        self.ask_then(
            title,
            body,
            action,
            danger,
            host,
            method,
            payload,
            |_, _| {},
            cx,
        )
    }

    /// As [`SettingsPage::ask`], with `then` once the change has been made (a host's page going back to the hosts).
    #[allow(clippy::too_many_arguments)]
    pub fn ask_then(
        &mut self,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        action: impl Into<SharedString>,
        danger: bool,
        host: String,
        method: &'static str,
        payload: Value,
        then: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.ask_answered(
            title,
            body,
            action,
            danger,
            host,
            method,
            payload,
            move |p, _, cx| then(p, cx),
            cx,
        )
    }

    /// As [`SettingsPage::ask_then`], with what the change answered.
    #[allow(clippy::too_many_arguments)]
    pub fn ask_answered(
        &mut self,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        action: impl Into<SharedString>,
        danger: bool,
        host: String,
        method: &'static str,
        payload: Value,
        then: impl Fn(&mut Self, Value, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let this = cx.entity().downgrade();
        let close = this.clone();
        let then = std::rc::Rc::new(then);
        let after = this.clone();
        let modal = cx.new(|_| {
            let m = ConfirmModal::new(
                title,
                vec![body.into()],
                action,
                move |_, cx| {
                    let (client, host, payload) = (client.clone(), host.clone(), payload.clone());
                    let (after, then) = (after.clone(), then.clone());
                    cx.spawn(async move |cx| {
                        let r = client
                            .mutate(&host, method, payload)
                            .await
                            .map_err(|e| e.to_string());
                        match r {
                            Ok(v) => {
                                let _ = after.update(cx, |p, cx| then(p, v, cx));
                                Ok(())
                            }
                            Err(e) => Err(e),
                        }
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
            View::Onboarding => self.render_onboarding(window, cx),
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
                            .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Text))
                            .into_any_element()
                    } else {
                        div()
                            .pt(px(8.))
                            .px(px(10.))
                            .child(div().h(px(1.)).bg(theme::line()))
                            .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Text))
                            .into_any_element()
                    },
                ));
            }
            for &t in group {
                let active = t == current;
                let this = this.clone();
                // Along the top (narrow), a tab is as wide as its words: `px-2.5`, the icon and `gap-2`.
                let width = px(42.)
                    + huntaway_widgets::text::text_width(
                        window,
                        t.label(),
                        theme::SANS,
                        13.,
                        FontWeight::NORMAL,
                    );
                let row = div()
                    .id(SharedString::from(format!("settings-tab-{}", t.id())))
                    .role(gpui::Role::Tab)
                    .aria_selected(active)
                    .child(huntaway_a11y::open(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Tab)
                            .selected(active)
                            .attr("id", format!("settings-tab-{}", t.id())),
                    ))
                    .relative()
                    .h_full()
                    .map(|d| if narrow { d.w(width) } else { d.w_full() })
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
        let nav = nav.a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::TabList).name("Settings"));
        page_frame(
            window,
            header(
                window,
                div().text_px(14.).semibold().child("Settings").a11y(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Heading(1)).text("Settings"),
                ),
            )
            .children(window_controls::bar_end(20.)),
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
                                .child(huntaway_a11y::open(
                                    huntaway_a11y::Node::new(huntaway_a11y::Role::TabPanel)
                                        .attr("id", "settings-tab-panel"),
                                ))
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

/// The release Update restarts onto (for the restart dialog and the sidebar).
pub fn server_staged_release(status: &Value) -> Option<String> {
    server::staged_release(status)
}

/// A paragraph of runs, `true` ones in the mono and the text colour, as the page's `<span className="font-mono">`s.
pub fn rich_para(parts: &[(bool, &str)]) -> AnyElement {
    let mut r = parts::Rich::new();
    for (code, t) in parts {
        r = if *code {
            r.mono(t, theme::fg())
        } else {
            r.sans(t, theme::muted())
        };
    }
    r.para(13., 19.5).into_any_element()
}

/// A line of red text for an error (`text-xs text-red-400`).
pub fn error_text_line(text: String) -> gpui::Div {
    parts::error_line(text)
}

/// A page's header bar (`h-12 border-b px-5`), with the narrow layout's menu button first. A page ends it with
/// `window_controls::bar_end` (HE-140).
pub fn header(window: &Window, title: impl IntoElement) -> gpui::Div {
    let narrow = huntaway_widgets::narrow(window);
    div()
        .child(huntaway_a11y::open(huntaway_a11y::Node::new(
            huntaway_a11y::Role::Banner,
        )))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .h(px(48.))
        .border_b_1()
        .border_color(theme::line())
        .px(px(if narrow { 12. } else { 20. }))
        .when(narrow, |d| {
            d.child(MenuButton::new(|_, _, cx| crate::app::open_drawer(cx)))
        })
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
        self.left.take_if(|(until, _)| *until < self.frame);
        let board = self.client.board().get();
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
            Some(Dialog::Skill(e)) => Some(e.clone().into_any_element()),
            Some(Dialog::Server(e)) => Some(e.clone().into_any_element()),
            Some(Dialog::Source(e)) => Some(e.clone().into_any_element()),
            Some(Dialog::SiteSignIns(e)) => Some(e.clone().into_any_element()),
            Some(Dialog::AddHost(e)) => Some(e.clone().into_any_element()),
            Some(Dialog::Join(e)) => Some(e.clone().into_any_element()),
            Some(Dialog::CopyLogin(e)) => Some(e.clone().into_any_element()),
            Some(Dialog::Restart(e)) => Some(e.clone().into_any_element()),
            None => None,
        };
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|p, e: &gpui::KeyDownEvent, _, cx| p.shortcut_key_down(e, cx)))
            .child(self.plugin_frames.wrap(body))
            .children(dialog)
            .children(self.confirm.clone())
    }
}
