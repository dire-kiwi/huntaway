//! A task, open (HE-141, G3.1): apps/web/src/components/task/TaskView.tsx and view/ in GPUI. [`TaskView`] is the task's
//! header (where it is, its agent, key, title, star; the reminder, the tabs, the browser and the panel's buttons),
//! the tab it shows, the column beside it (the Details tab's status and the rest of the details; else the key items)
//! and the browser's pane with the bar that resizes it. [`frame::TaskPanel`] puts it where the route says: a dialog over
//! the board (`?task=<id>`), collapsed into a side panel (`&side`), or the whole screen in the narrow layout.
//!
//! Everything comes from huntaway-client: the task, its project, configs and host from the merged board (a task not
//! on it, a routine's thread, from `tasks.get`), and every change goes through `Client::mutate` (`tasks.update`,
//! `tasks.send`, `tasks.stop`, `tasks.delete`, `git.setupWorktree`), whose event updates the board.
//!
//! Slots for the parts other tasks build: [`thread_view`] (G3.2's `ThreadView`), [`composer_view`] (G3.4), and the
//! placeholders of slots.rs for the Changes, Code, Terminal, Review and Browser tabs.

mod agent;
mod checks;
mod described;
pub mod details;
mod fields;
pub mod frame;
mod key_items;
mod levels;
mod lists;
pub mod merges;
pub mod model;
pub mod page;
mod panels;
mod review_thread;
pub mod section;
pub mod slots;
mod status;
pub mod terminal;
mod worktree;

use gpui::{
    AnyElement, AnyView, App, AppContext, Bounds, Context, Entity, FontWeight, IntoElement,
    MouseButton, ParentElement, Pixels, Render, SharedString, Styled, Window, div,
    linear_color_stop, linear_gradient, prelude::*, px,
};
use huntaway_a11y::A11yExt;
use huntaway_client::Client;
use huntaway_client::board::{Board, HostItem};
use huntaway_client::route::Router;
use huntaway_client::storage::{BROWSER_SHARE, Store};
use huntaway_editor::{InputEvent, InputStyle, TextInput};
use huntaway_protocol::domain::Task;
use huntaway_widgets::controls::{Button, IconButton};
use huntaway_widgets::popover::Measured;
use huntaway_widgets::text::{TextStyles, sized_text, text_width};
use huntaway_widgets::theme::{self, alpha, white};
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

pub use frame::TaskPanel;
pub use model::{Mode, Tab};

use model::{TabsOf, facts, task_key};

/// The thread of `task_id` on `host`, as the Thread tab shows it, with its composer.
///
/// G3.2 replaces this with its `ThreadView` (rust/ui/src/thread/), built from the client and the task; until then it's
/// the empty thread's notice over the composer's placeholder.
pub fn thread_view(
    client: &Client,
    router: Option<Router>,
    host: &str,
    task: &Task,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let composer = composer_view(client, host, task, composer_placeholder(task), window, cx);
    let notice = if model::is_assistant(task) {
        vec![(
            false,
            "This is your assistant: one conversation that lasts, outside every project. Ask it anything; it hands code work to project tasks.",
        )]
    } else if model::is_pens_thread(task) {
        vec![(
            false,
            "This thread keeps your pens: the tabs over the profile's board. Tell it what you're working on, or what to park, and it puts those tasks in pens, makes, renames and orders them, and hides the ones you're not on.",
        )]
    } else if model::is_pen_thread(task) {
        vec![(
            false,
            "This is the pen's own thread: one conversation that lasts, about the tasks in this pen. Its agent can say how they're going, add tasks to the pen, start or chase them, and keep notes on what the pen is for.",
        )]
    } else if task.kind == huntaway_protocol::domain::TaskKind::Review {
        vec![(false, review_thread::empty_and_placeholder(task).0)]
    } else if model::is_stack_thread(task) {
        vec![(
            false,
            "This is the stack's own thread: one conversation that lasts, about the stack as a whole. Ask it to restack the levels onto each other, push them or put their pull requests right; the levels' agents hand it that work too.",
        )]
    } else {
        vec![
            (false, "No agent has worked on this yet. Press "),
            (true, "Start"),
            (
                false,
                " or send instructions below; the task description is included automatically.",
            ),
        ]
    };
    // The task's thread (G3.2), read whether or not an agent has worked on it (a thread can have requests and no
    // items, an assistant's its routines' reports before its own agent has run); while it has nothing to show, the
    // notice, as Thread.tsx's `empty`.
    let thread = {
        let (client, router, host) = (client.clone(), router.clone(), host.to_owned());
        let id = task.id.clone();
        Some(cx.new(|cx| {
            let mut v = crate::thread::ThreadView::new(client, &id, cx);
            v.router = router;
            v.set_fetched(&host, std::sync::Arc::new(task.clone()), cx);
            v
        }))
    };
    let summaries = cx.new(|cx| {
        crate::review::summary::SummaryBar::new(
            client.clone(),
            router,
            host.to_owned(),
            task.id.clone(),
            cx,
        )
    });
    let background = thread.as_ref().map(|thread| {
        let (client, host) = (client.clone(), host.to_owned());
        cx.new(|cx| {
            crate::thread::background::BackgroundBanner::new(client, host, thread.clone(), cx)
        })
    });
    cx.new(|cx| {
        if let Some(thread) = &thread {
            cx.observe(thread, |_, _, cx| cx.notify()).detach();
        }
        slots::ThreadPlaceholder {
            notice,
            composer,
            thread,
            summaries,
            reviews: false,
            background,
        }
    })
    .into()
}

/// The thread's subagents in the column beside it (SubagentsSection.tsx): each shows its own thread. None while it has
/// none.
fn subagents_section(thread: &Entity<crate::thread::ThreadView>, cx: &App) -> Option<AnyElement> {
    let list = thread.read(cx).subagent_list();
    if list.is_empty() {
        return None;
    }
    let running = list
        .iter()
        .filter(|s| s.status == crate::thread::model::SubagentStatus::Running)
        .count();
    let settled = list.len() - running;
    let counts = [
        (running > 0).then(|| format!("{running} running")),
        (settled > 0).then(|| format!("{settled} done")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" \u{b7} ");
    let mut rows = div().flex().flex_col();
    for s in list {
        let meta = [
            s.agent_type.clone(),
            s.model.clone(),
            s.activity
                .clone()
                .filter(|_| s.status == crate::thread::model::SubagentStatus::Running),
        ]
        .into_iter()
        .flatten()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{b7} ");
        let (t, id) = (thread.clone(), s.id.clone());
        rows = rows.child(
            div()
                .id(SharedString::from(format!("subagent-{}", s.id)))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .px(px(8.))
                .py(px(6.))
                .cursor_pointer()
                .hover(|d| d.bg(white(0.05)))
                .on_click(move |_, _, cx| {
                    t.update(cx, |v, cx| v.show_subagent(Some(id.clone()), cx));
                })
                .child(icon(Icon::Bot, 13., theme::muted()))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .truncate()
                                .text_px(12.5)
                                .line_height(px(18.75))
                                .text_color(theme::fg())
                                .child(huntaway_a11y::text(s.title())),
                        )
                        .when(!meta.is_empty(), |d| {
                            d.child(
                                div()
                                    .truncate()
                                    .text_px(11.)
                                    .line_height(px(16.5))
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(meta)),
                            )
                        }),
                )
                .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button)),
        );
    }
    let right = div()
        .text_px(11.5)
        .text_color(theme::faint())
        .child(huntaway_a11y::text(counts))
        .into_any_element();
    Some(
        section::section("Subagents", Some(right), Some(rows.into_any_element()))
            .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).attr("data-subagents", ""))
            .into_any_element(),
    )
}

/// The composer under a tab (the thread's, kept under every other tab): what is typed in it goes to the task's agent.
/// `placeholder` is the field's own for a kind of thread (the assistant's…), else the composer's. G3.4's
/// ([`crate::composer`]).
pub fn composer_view(
    client: &Client,
    host: &str,
    task: &Task,
    placeholder: Option<&'static str>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    crate::composer::composer_view(client, host, task, placeholder, window, cx)
}

/// A thread with its composer under it, as Thread.tsx's `[data-thread]` has them (the subagent's bar, the scroller, the
/// composer), without the rest of the task's view: rust/web's `?page=thread&composer=1`, for comparing a thread whose
/// screen takes in the composer (ui-cases.json's `thread.subagent.own`). The composer comes once the thread has its task.
pub struct ThreadWithComposer {
    pub thread: Entity<crate::thread::ThreadView>,
    client: Client,
    composer: Option<AnyView>,
}

impl ThreadWithComposer {
    pub fn new(
        client: Client,
        thread: Entity<crate::thread::ThreadView>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&thread, |_, _, cx| cx.notify()).detach();
        Self {
            thread,
            client,
            composer: None,
        }
    }
}

impl Render for ThreadWithComposer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.composer.is_none() {
            let thread = self.thread.read(cx);
            if let Some(task) = thread.task().cloned() {
                let host = thread.host().to_owned();
                self.composer = Some(composer_view(
                    &self.client,
                    &host,
                    &task,
                    composer_placeholder(&task),
                    window,
                    cx,
                ));
            }
        }
        huntaway_widgets::text::page(div())
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::bg())
            .child(div().min_h_0().flex_1().child(self.thread.clone()))
            .children(self.composer.clone())
    }
}

/// The composer's placeholder for a kind of thread (TabContent.tsx's `placeholder`).
fn composer_placeholder(task: &Task) -> Option<&'static str> {
    if model::is_assistant(task) {
        Some("Message your assistant…")
    } else if model::is_pens_thread(task) {
        Some("What are you working on? E.g. today it's the pricing page and the footer fix")
    } else if model::is_pen_thread(task) {
        Some(
            "Ask about this pen's tasks, or what to do next: e.g. how's it going, or add a task for the footer fix",
        )
    } else if task.kind == huntaway_protocol::domain::TaskKind::Review {
        Some(review_thread::empty_and_placeholder(task).1)
    } else {
        None
    }
}

/// Told a tab was picked: the caller's own (`true`) or another.
pub type OnPick = std::rc::Rc<dyn Fn(bool, &mut App)>;

/// A tab of the caller's own, first of the task's tabs (a learning subject's guide: HE-137): TaskView.tsx's `ExtraTab`.
pub struct ExtraTab {
    pub id: String,
    /// What fills the main area while it's shown.
    pub content: AnyView,
    /// The caller shows it (its route says so): the view is on it whatever tab was picked before.
    pub shown: bool,
    /// A tab was picked: the caller's own (`true`) or another.
    pub on_pick: OnPick,
}

/// The task view's state for the task it shows.
pub struct TaskView {
    client: Client,
    router: Option<Router>,
    store: Option<Store>,
    task_id: String,
    mode: Mode,
    /// The tab picked here, and the task (and whether it was found) it was picked for.
    picked: Tab,
    shown_for: (String, bool),
    /// Why a mark, a start or a stop failed: under the header.
    mark_err: Option<String>,
    /// The header's title while it's renamed.
    title_edit: Option<Entity<TextInput>>,
    pub(crate) details: details::DetailsState,
    /// The plugins' panels it shows (panels.rs).
    plugin_frames: crate::plugins::PluginFrames,
    thread: Option<(String, AnyView)>,
    composer: Option<(String, AnyView)>,
    browser: bool,
    desktop: bool,
    /// G3.6: the terminals visited (kept, so switching tabs keeps their connections), by `<host>:<task>:<tab>`; the
    /// terminal tools opened here, by task and tool; the browser's stream and the desktop view while they're open; the
    /// host's `desktop.status`; and whether the terminal shown takes the keyboard on the next frame.
    terminals: Vec<(String, Entity<terminal::TerminalPane>)>,
    open_tools: Vec<(String, String)>,
    browser_stream: Option<(String, Entity<crate::browser::BrowserStream>)>,
    /// HE-62: the desktop app's own browser of a task on its host, by `<host>:<task>`: kept, closed and off-screen,
    /// once it was opened (`keptFor`), so its page stays for the agent.
    browser_webview: Option<(String, Entity<crate::webview::BrowserWebview>)>,
    desktop_pane: Option<(String, Entity<crate::desktop::DesktopPane>)>,
    desktop_status: Option<(String, huntaway_client::query::Query, gpui::Task<()>)>,
    activate: bool,
    /// The tab a page switch opens the task on (task::page), once it's found.
    open_tab: Option<Tab>,
    /// The browser's share of the width, and the body's box while its bar is dragged.
    share: f32,
    dragging: Option<Bounds<Pixels>>,
    root: Measured,
    /// Its width as the frame it's in lays it out (the side panel's, the dialog's), known before it's measured.
    frame_width: Option<f32>,
    title_box: Measured,
    /// The title row, and the controls at its end (with the panel's buttons), as last laid out: how far they overflow.
    row_box: Measured,
    controls_box: Measured,
    /// The width the controls need beside the title, measured when they didn't fit (`useControlsFit`), for this task.
    controls_need: (String, f32),
    /// The task from `tasks.get`, when the board hasn't it (a routine's thread), and whether that is being read.
    sought: Option<HostItem<Task>>,
    seeking: bool,
    /// G3.5: the context pill of the task shown (by `<host>:<task>`).
    context_pill: Option<(String, Entity<crate::review::context::ContextPill>)>,
    /// HE-112: the header's Agents pill, by the task it lists the subagents of.
    agents_pill: Option<(String, Entity<crate::thread::agents::AgentsPill>)>,
    /// A review thread's view: the latest review or summary beside it, by `<host>:<task>:<thread>`.
    review_aside: Option<(String, AnyView)>,
    /// The caller's tab ([`ExtraTab`]), and what the column beside the thread shows in place of the key items (a
    /// learning subject's objectives), a tab of its own where there's no room for the column (HE-130).
    extra: Option<ExtraTab>,
    aside: Option<AnyView>,
    /// The host's board the view is open on, when the task isn't on it yet.
    _follow: gpui::Task<()>,
}

const SIDE_WIDTH: f32 = 320.;

fn clamp_share(n: f32) -> f32 {
    n.clamp(0.2, 0.8)
}

impl TaskView {
    /// The task `task_id` from `client`'s board, shown as `mode`; `router` for the panel's buttons and links,
    /// `store` for what the page keeps (the browser's share).
    pub fn new(
        client: Client,
        router: Option<Router>,
        store: Option<Store>,
        task_id: String,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = client.board().clone();
        let follow = cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = board.changes();
            while changes.next().await.is_some() {
                if this
                    .update(cx, |view, cx| {
                        view.seek(cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        let share = store
            .as_ref()
            .and_then(|s| BROWSER_SHARE.get(s))
            .and_then(|v| v.parse().ok())
            .map_or(0.5, clamp_share);
        let opening =
            model::opening_tab(model::find_task(&client.board().get(), &task_id).map(|t| &*t.item));
        let plugin_frames = crate::plugins::PluginFrames::new(
            client.clone(),
            router.clone(),
            |v: &mut Self| &mut v.plugin_frames,
            cx,
        );
        let mut view = Self {
            details: details::DetailsState::new(window, cx),
            plugin_frames,
            client,
            router,
            store,
            shown_for: (task_id.clone(), false),
            task_id,
            mode,
            picked: opening,
            mark_err: None,
            title_edit: None,
            thread: None,
            composer: None,
            browser: false,
            desktop: false,
            terminals: vec![],
            open_tools: vec![],
            browser_stream: None,
            browser_webview: None,
            desktop_pane: None,
            desktop_status: None,
            activate: false,
            open_tab: None,
            share,
            dragging: None,
            root: Measured::default(),
            frame_width: None,
            title_box: Measured::default(),
            row_box: Measured::default(),
            controls_box: Measured::default(),
            controls_need: (String::new(), 0.),
            sought: None,
            seeking: false,
            context_pill: None,
            agents_pill: None,
            review_aside: None,
            extra: None,
            aside: None,
            _follow: follow,
        };
        // A page switch (task::page): the tab, the browser or the desktop view it opens with.
        if let Some(o) = page::take_opening() {
            view.open_tab = o.tab;
            view.browser = o.browser;
            view.desktop = o.desktop && !o.browser;
        }
        view.seek(cx);
        view
    }

    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    /// The caller's own tab (TaskView.tsx's `extra`).
    pub fn set_extra(&mut self, extra: Option<ExtraTab>, cx: &mut Context<Self>) {
        self.extra = extra;
        cx.notify();
    }

    /// What the column beside the thread shows in place of the key items (TaskView.tsx's `aside`).
    pub fn set_aside(&mut self, aside: Option<AnyView>, cx: &mut Context<Self>) {
        self.aside = aside;
        cx.notify();
    }

    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            cx.notify();
        }
    }

    /// The width the frame it's in gives it (inside its borders): what it lays itself out for from the frame it's put
    /// there, rather than for the width it had before (a dialog collapsed into the side panel).
    pub fn set_frame_width(&mut self, width: Option<f32>) {
        self.frame_width = width;
    }

    /// The task as the board has it, else as `tasks.get` found it.
    fn task(&self, board: &Board) -> Option<HostItem<Task>> {
        model::find_task(board, &self.task_id)
            .cloned()
            .or_else(|| self.sought.clone())
    }

    /// A task the loaded board hasn't got (a routine's thread, which the snapshot leaves out): read with `tasks.get`
    /// once, from the page's own host (useSoughtTask.ts).
    fn seek(&mut self, cx: &mut Context<Self>) {
        let board = self.client.board().get();
        if !board.loaded
            || model::find_task(&board, &self.task_id).is_some()
            || self.sought.is_some()
            || self.seeking
        {
            return;
        }
        let Some(host) = board.local_host_id.clone() else {
            return;
        };
        self.seeking = true;
        let client = self.client.clone();
        let id = self.task_id.clone();
        cx.spawn(async move |this, cx| {
            let r = client.call(&host, "tasks.get", json!({ "id": id })).await;
            let found = r
                .ok()
                .and_then(|v| serde_json::from_value::<Task>(v).ok())
                .map(|t| HostItem {
                    host_id: host.as_str().into(),
                    item: std::sync::Arc::new(t),
                });
            this.update(cx, |view, cx| {
                view.seeking = false;
                view.sought = found;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // Changes.

    /// Calls `method` on the task's host as a change; `done` gets why it failed (None for a success or an
    /// interruption).
    pub(crate) fn mutate(
        &self,
        host: &str,
        method: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Value, Option<String>>, &mut Context<Self>) + 'static,
    ) {
        let client = self.client.clone();
        let host = host.to_owned();
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, method, payload).await;
            let r = r.map_err(|e| model::error_text(&e));
            this.update(cx, |view, cx| {
                done(view, r, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `tasks.update` with `patch`.
    pub(crate) fn update_task(
        &self,
        task: &HostItem<Task>,
        patch: Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Value, Option<String>>, &mut Context<Self>) + 'static,
    ) {
        self.mutate(
            &task.host_id,
            "tasks.update",
            json!({ "id": task.id, "patch": patch }),
            cx,
            done,
        );
    }

    /// Runs a change whose failure shows under the header, as `what: why`.
    fn run_showing(
        &mut self,
        what: &'static str,
        task: &HostItem<Task>,
        method: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
    ) {
        self.mark_err = None;
        self.mutate(&task.host_id, method, payload, cx, move |view, r, _| {
            if let Err(Some(why)) = r {
                view.mark_err = Some(format!("{what}: {why}"));
            }
        });
    }

    // The tab.

    pub(crate) fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if model::is_terminal_tab(&tab) && self.mode == Mode::Panel {
            self.set_panel_expanded(true);
        }
        self.activate = model::is_terminal_tab(&tab);
        if let Some(e) = &self.extra {
            let own = e.id == tab;
            (e.on_pick.clone())(own, cx);
            if own {
                cx.notify();
                return;
            }
        }
        self.picked = tab;
        cx.notify();
    }

    fn set_panel_expanded(&self, expanded: bool) {
        if let Some(r) = &self.router {
            r.set_panel_expanded(expanded);
        }
    }

    fn close(&self) {
        let Some(r) = &self.router else { return };
        // G3.7: the assistant's page goes back to its profile's board (TaskView.tsx's `back`).
        if self.mode == Mode::Page {
            let board = self.client.board().get();
            if let Some(t) = self.task(&board).filter(|t| model::is_assistant(t))
                && let Some(p) = board
                    .profiles
                    .iter()
                    .find(|p| *p.host_id == *t.host_id && p.id == t.profile_id)
            {
                r.go(&huntaway_client::route::Route::Profile {
                    profile: p.name.clone(),
                });
                return;
            }
        }
        match self.mode {
            Mode::Modal => r.close_task_modal(false),
            _ => r.close_task(false),
        }
    }

    /// The header's crumb (TaskView.tsx' `toProject`): to the task's group, profile, assistant, Learn page or board,
    /// with the task still open over it where it's in a dialog or the side panel.
    fn to_project(&self, host: &str, task: &Task) {
        use huntaway_client::route::{self as r, Route};
        let Some(router) = &self.router else { return };
        let board = self.client.board().get();
        let project = model::project_of(&board, host, task);
        let profile = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *host && p.id == task.profile_id)
            .map(|p| p.name.clone());
        let fx = facts(task);
        let page = self.mode == Mode::Page;
        let with_task = |route: Route| {
            if page {
                r::href(&route)
            } else {
                format!("{}?task={}", r::href(&route), r::encode_component(&task.id))
            }
        };
        let url = if model::is_group_task(task) {
            with_task(Route::Group {
                host_id: host.to_owned(),
                group: task.group_name.clone().unwrap_or_default(),
            })
        } else if let (true, Some(p)) = (fx.learning_thread, project) {
            r::href(&Route::Learn {
                project_id: p.id.clone(),
                subject: None,
                guide: None,
            })
        } else if let (true, Some(p)) = (fx.learning_thread, &profile) {
            r::href(&Route::ProfileLearn {
                profile: p.clone(),
                subject: None,
                guide: None,
            })
        } else if let (true, Some(p)) = (fx.scratch && task.project_id.is_none(), &profile) {
            with_task(Route::Profile { profile: p.clone() })
        } else if let (true, Some(p)) = (fx.assistant, &profile) {
            r::href(&Route::Profile { profile: p.clone() })
        } else if let (true, Some(p)) = (model::is_routine(task), &profile) {
            r::href(&Route::Assistant { profile: p.clone() })
        } else if let Some(p) = project {
            with_task(Route::Board {
                project_id: p.id.clone(),
            })
        } else {
            return;
        };
        router.navigate(&url, false);
    }

    // The header's title.

    fn start_title_edit(&mut self, task: &Task, window: &mut Window, cx: &mut Context<Self>) {
        // The title's box is measured again once it's shown again, perhaps with another title.
        self.title_box = Measured::default();
        let title = task.title.clone();
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_text(&title)
                .with_style(InputStyle {
                    height: Some(px(28.)),
                    ..InputStyle::field()
                })
                // Escape ends the rename (TitleEditor's), not the panel.
                .with_keys(huntaway_editor::Keys {
                    escape: huntaway_editor::EnterKey::Emit,
                    ..huntaway_editor::Keys::field()
                })
        });
        input.update(cx, |i, cx| {
            let all = huntaway_editor::Selection {
                anchor: title.len(),
                head: title.len(),
            };
            i.select(all, cx);
            i.focus(window, cx);
        });
        cx.subscribe_in(&input, window, |view, _, e: &InputEvent, _, cx| match e {
            InputEvent::Submit(_) | InputEvent::Blurred => view.save_title(cx),
            InputEvent::Escape => {
                view.title_edit = None;
                cx.notify();
            }
            _ => {}
        })
        .detach();
        self.title_edit = Some(input);
        cx.notify();
    }

    /// TitleEditor's `save`: a blank or unchanged title leaves it as it was; a failure goes back to editing what was
    /// typed, saying why.
    fn save_title(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.title_edit.take() else {
            return;
        };
        let typed = input.read(cx).text();
        cx.notify();
        let board = self.client.board().get();
        let Some(task) = self.task(&board) else {
            return;
        };
        if typed.trim().is_empty() || typed == task.title {
            return;
        }
        self.mark_err = None;
        self.update_task(
            &task,
            json!({ "title": typed.trim() }),
            cx,
            move |view, r, _| {
                if let Err(Some(why)) = r {
                    view.title_edit = Some(input);
                    view.mark_err = Some(format!("Couldn't rename the task: {why}"));
                }
            },
        );
    }

    // Drawing.

    fn render_missing(&mut self, loaded: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .when(self.mode != Mode::Page, |d| {
                d.child(
                    div()
                        .flex()
                        .h(px(48.))
                        .flex_none()
                        .items_center()
                        .justify_end()
                        .px(px(12.))
                        .child(self.panel_buttons(cx)),
                )
            })
            .child(
                div()
                    .p(px(32.))
                    .text_color(theme::muted())
                    .child(if loaded && !self.seeking {
                        "Task not found."
                    } else {
                        "Loading task…"
                    }),
            )
            .into_any_element()
    }

    /// Expand into a dialog or back into the side panel, and close (`PanelButtons`); none in the narrow layout, which
    /// has the back button.
    fn panel_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let expanded = self.mode == Mode::Expanded;
        let modal = self.mode == Mode::Modal;
        let this = cx.entity();
        let close = this.clone();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .when(!modal, |d| {
                d.child(
                    IconButton::new(
                        "expand",
                        if expanded {
                            Icon::Minimize2
                        } else {
                            Icon::Maximize2
                        },
                        14.,
                    )
                    .title(if expanded {
                        "Collapse into the side panel"
                    } else {
                        "Expand into a dialog"
                    })
                    .on_click(move |_, _, cx| {
                        this.read(cx).set_panel_expanded(!expanded);
                    }),
                )
            })
            .child(
                IconButton::new("close", Icon::X, 16.)
                    .title("Close (Esc)")
                    .on_click(move |_, _, cx| close.read(cx).close()),
            )
    }
}

/// What the header and body are drawn from, worked out once a frame.
struct Frame {
    task: HostItem<Task>,
    board: Board,
    narrow: bool,
    wide: bool,
    width: Option<f32>,
    tabs: Vec<Tab>,
    shown: Tab,
    tab: Tab,
    /// G5.3: the task's workflow runs and its project's workflows (`useWorkflowRuns`), once read.
    workflows: Option<huntaway_protocol::contracts::TaskWorkflowRuns>,
}

impl Render for TaskView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.client.board().get();
        let Some(task) = self.task(&board) else {
            return self.render_missing(board.loaded, cx);
        };
        // The opening tab is picked when the task opens, or once it's found.
        if self.shown_for != (self.task_id.clone(), true) {
            self.shown_for = (self.task_id.clone(), true);
            // Another task's header: what was measured of the last one's doesn't count for its controls' fit.
            self.title_box = Measured::default();
            self.row_box = Measured::default();
            self.controls_box = Measured::default();
            self.picked = slots::asked_tab().unwrap_or_else(|| model::opening_tab(Some(&task)));
            if let Some(tab) = self.open_tab.take() {
                self.select_tab(tab, cx);
            }
        }
        self.mark_seen(&task, cx);
        let narrow = huntaway_widgets::narrow(window);
        let width = self
            .frame_width
            .or_else(|| self.root.get().map(|b| f32::from(b.size.width)));
        // Its first frame only measures it: what it shows depends on its width (a column beside the tab, the
        // controls beside the title), which React's layout knows as it first draws.
        if width.is_none() {
            return div()
                .relative()
                .size_full()
                .child(self.root.measure())
                .into_any_element();
        }
        // A reviewer's, summarizer's or workflow step's thread has a view of its own (`ReviewThreadView`).
        if task.kind == huntaway_protocol::domain::TaskKind::Review
            && let Some(w) = width
        {
            return self.review_thread(task, board, w, window, cx);
        }
        let wide = width.map_or(!narrow, |w| w >= model::WIDE);
        let project = model::project_of(&board, &task.host_id, &task).cloned();
        let workflows = crate::workflows::run::runs_of(&self.client, &task, window, cx);
        let tabs = model::tabs(
            &task,
            &TabsOf {
                project: project.as_ref().map(|p| &*p.item),
                workflow_tabs: crate::workflows::run::workflow_tabs(workflows.as_ref()),
                extra: self.extra.as_ref().map(|e| e.id.as_str()),
                aside_tab: self.aside.is_some() && !wide,
            },
        );
        // The caller's tab while its route shows it; else the tab picked here.
        let tab = match &self.extra {
            Some(e) if e.shown => e.id.clone(),
            _ => self.picked.clone(),
        };
        let shown = model::shown_tab(&task, &tabs, &tab);
        let f = Frame {
            task,
            board,
            narrow,
            wide,
            width,
            tabs,
            shown,
            tab,
            workflows,
        };
        let header = self.header(&f, window, cx);
        let body = self.body(&f, window, cx);
        let moving = self.move_dialog(cx);
        let view = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .child(self.root.measure())
            .child(header)
            .child(body)
            .when_some(self.dragging, |d, bounds| {
                d.child(self.drag_cover(bounds, cx))
            })
            .children(self.details.modals())
            .children(moving);
        self.plugin_frames.wrap(view).into_any_element()
    }
}

impl TaskView {
    /// Opened (and shown) in In review, the task has been seen there: it isn't marked new on the board any more.
    fn mark_seen(&mut self, task: &HostItem<Task>, cx: &mut Context<Self>) {
        if !model::unread_in_review(task) || self.details.marked_seen.as_deref() == Some(&task.id) {
            return;
        }
        self.details.marked_seen = Some(task.id.clone());
        self.update_task(task, json!({ "review_unread": false }), cx, |_, _, _| {});
    }

    fn header(&mut self, f: &Frame, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let task = &f.task;
        let board = &f.board;
        let project = model::project_of(board, &task.host_id, task);
        let fx = facts(task);
        let routine = model::is_routine(task);
        let profile_name = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *task.host_id && p.id == task.profile_id)
            .map(|p| p.name.clone());
        let group = model::is_group_task(task).then(|| task.group_name.clone().unwrap_or_default());
        let profile_scratch = fx.scratch && task.project_id.is_none();
        let key = task_key(task, project.map(|p| &*p.item));
        let where_label: Option<String> = if let Some(g) = &group {
            Some(g.clone())
        } else if profile_scratch || fx.assistant {
            profile_name.clone()
        } else if routine {
            profile_name.as_ref().map(|p| format!("{p}'s assistant"))
        } else if fx.learning_thread {
            Some(format!(
                "{} · Learn",
                project
                    .map(|p| p.name.clone())
                    .or(profile_name.clone())
                    .unwrap_or_default()
            ))
        } else {
            project.map(|p| p.name.clone())
        };
        let page = self.mode == Mode::Page;
        let narrow = f.narrow;

        // The controls beside the title, while they fit there; else in a row of their own (`useControlsFit`): when the
        // title (as last laid out) is short of `TITLE_MIN` of its width, or the row overflows, the width they'd need is
        // kept, and they go back once the view is that wide. Taken as soon as it's measured, in this frame: a notify
        // from inside the render would wait for the next input to be drawn.
        let fits = |need: &(String, f32)| {
            f.wide && (f.width.is_none() || need.0 != task.id || f.width.unwrap_or(0.) >= need.1)
        };
        if fits(&self.controls_need)
            && self.title_edit.is_none()
            && let (Some(w), Some(title_box)) = (f.width, self.title_box.get())
        {
            let title_w = f32::from(text_width(
                window,
                &task.title,
                theme::SANS,
                13.5,
                FontWeight::NORMAL,
            ));
            // How far the row's controls run past its padding.
            let overflow = match (self.row_box.get(), self.controls_box.get()) {
                (Some(row), Some(controls)) => {
                    f32::from(controls.right() - (row.right() - px(12.))).max(0.)
                }
                _ => 0.,
            };
            let short = title_w.min(model::TITLE_MIN) - f32::from(title_box.size.width) + overflow;
            if short > 0.5 {
                // The shortfall is the last layout's (the boxes'), so it's added to the view's width in that layout
                // rather than this frame's, which a resize or a frame still settling can have changed
                // (`useControlsFit` takes the row's width as it measures).
                let laid = self.root.get().map_or(w, |b| f32::from(b.size.width));
                self.controls_need = (task.id.clone(), laid + short);
            }
        }
        let in_row = fits(&self.controls_need);

        let this = cx.entity();
        let title: AnyElement = match &self.title_edit {
            Some(input) => div()
                .min_w_0()
                .flex_1()
                .max_w(px(448.))
                .child(input.clone())
                .into_any_element(),
            None => {
                let t = task.clone();
                let this = this.clone();
                div()
                    .id("title")
                    .relative()
                    .min_w_0()
                    .flex_shrink_1()
                    .truncate()
                    .text_px(13.5)
                    .line_height(px(20.25))
                    .text_color(theme::fg())
                    .tooltip(huntaway_widgets::tooltip::text("Double-click to rename"))
                    .on_click(move |e, window, cx| {
                        if e.click_count() >= 2 {
                            this.update(cx, |v, cx| v.start_title_edit(&t, window, cx));
                        }
                    })
                    .child(self.title_box.measure())
                    .child(window_controls::no_drag())
                    .child(huntaway_a11y::text(SharedString::from(task.title.clone())))
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Heading(1))
                            .title("Double-click to rename"),
                    )
                    .into_any_element()
            }
        };
        let pin = (self.title_edit.is_none() && task.title_pinned).then(|| {
            let t = task.clone();
            let this = this.clone();
            div()
                .id("unpin")
                .flex_none()
                .ml(px(-4.))
                .rounded(px(4.))
                .p(px(2.))
                .hover(|s| s.bg(theme::raised()))
                .tooltip(huntaway_widgets::tooltip::text(
                    "Renamed by hand, so it keeps this title. Click to let the title follow your messages again.",
                ))
                .on_click(move |_, _, cx| {
                    this.update(cx, |v, cx| {
                        v.mark_err = None;
                        v.update_task(&t, json!({ "title_pinned": false }), cx, |v, r, _| {
                            if let Err(Some(why)) = r {
                                v.mark_err = Some(format!("Couldn't unpin the title: {why}"));
                            }
                        })
                    })
                })
                .child(icon(Icon::Pin, 12., theme::faint()))
                .child(window_controls::no_drag())
        });
        let star = {
            let t = task.clone();
            let this = this.clone();
            let starred = task.starred;
            div().flex_none().ml(px(-4.)).child(
                IconButton::new("star", Icon::Star, 14.)
                    .title(if starred {
                        "Unstar"
                    } else {
                        "Star (lists it in the sidebar)"
                    })
                    .active(false)
                    .on_click(move |_, _, cx| {
                        this.update(cx, |v, cx| {
                            v.update_task(&t, json!({ "starred": !starred }), cx, |v, r, _| {
                                if let Err(Some(why)) = r {
                                    v.mark_err = Some(why);
                                }
                            })
                        })
                    }),
            )
        };
        let back = (page || narrow).then(|| {
            let this = this.clone();
            div().flex_none().when(narrow, |d| d.ml(px(-6.))).child(
                IconButton::new("back", Icon::ChevronLeft, if narrow { 20. } else { 16. })
                    .title("Back")
                    .on_click(move |_, _, cx| this.read(cx).close()),
            )
        });
        let run = self.run_button(f, cx);
        let controls = self.controls(f, window, cx);
        let row = div()
            .relative()
            .child(self.row_box.measure())
            .flex()
            .h(px(48.))
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .children(back)
            .when(!narrow, |d| {
                let label = where_label.unwrap_or_default();
                let (crumb_host, crumb_task) = (task.host_id.to_string(), (**task).clone());
                let this = this.clone();
                d.child(
                    div()
                        .id("where")
                        .flex_none()
                        .when(!page, |d| d.pl(px(4.)))
                        .text_px(12.5)
                        .line_height(px(18.75))
                        .text_color(theme::muted())
                        .hover(|s| s.text_color(theme::fg()))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            this.read(cx).to_project(&crumb_host, &crumb_task)
                        })
                        .child(sized_text(
                            window,
                            label.clone(),
                            theme::SANS,
                            12.5,
                            FontWeight::NORMAL,
                        ))
                        .a11y(huntaway_a11y::button(label)),
                )
                .child(icon(Icon::ChevronRight, 12., theme::faint()))
            })
            .child(self.agent_icon(board, task))
            .child(
                div()
                    .flex_none()
                    .ml(px(-4.))
                    .mono()
                    .text_px(12.)
                    .line_height(px(18.))
                    .text_color(theme::faint())
                    .child(sized_text(
                        window,
                        key,
                        theme::MONO,
                        12.,
                        FontWeight::NORMAL,
                    )),
            )
            .child(title)
            .children(pin)
            .child(star)
            .child(
                div()
                    .relative()
                    .child(self.controls_box.measure())
                    .child(window_controls::no_drag())
                    .ml_auto()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .when(in_row, |d| d.children(controls.clone_for_row()))
                    .when(narrow, |d| d.children(run.clone_for_row()))
                    .when(self.mode != Mode::Page && !narrow, |d| {
                        d.child(self.panel_buttons(cx))
                    }),
            )
            .when(page, |d| {
                d.child(window_controls::space(window_controls::Side::Right, 12.))
            });
        let second = (!in_row).then(|| {
            let mut row = div()
                .relative()
                .child(window_controls::no_drag())
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .pb(px(8.))
                .when(!narrow, |d| d.flex_wrap())
                .when(narrow, |d| d.pr(px(16.)).overflow_hidden());
            row = row.children(controls.into_elements());
            if narrow {
                // `mask-image: linear-gradient(to right, black calc(100% - 1.5rem), transparent)`: the row fades out at
                // its right edge.
                row = row.child(div().absolute().top_0().bottom_0().right_0().w(px(24.)).bg(
                    linear_gradient(
                        90.,
                        linear_color_stop(alpha(theme::bg(), 0.), 0.),
                        linear_color_stop(theme::bg(), 1.),
                    ),
                ));
            }
            row
        });
        let err = self.mark_err.clone().map(|e| {
            let this = this.clone();
            div()
                .flex()
                .items_start()
                .gap(px(4.))
                .px(px(12.))
                .pb(px(8.))
                .text_px(11.5)
                .line_height(px(17.25))
                .text_color(theme::tw::red_400())
                .child(window_controls::no_drag())
                .child(div().min_w_0().flex_1().child(huntaway_a11y::text(e)))
                .child(
                    IconButton::new("dismiss", Icon::X, 12.)
                        .title("Dismiss")
                        .on_click(move |_, _, cx| {
                            this.update(cx, |v, cx| {
                                v.mark_err = None;
                                cx.notify();
                            })
                        }),
                )
        });
        div()
            .flex_none()
            .border_b_1()
            .border_color(theme::line())
            // The title's row, the h1's parent (what's beside the title is in it, a row of its own isn't).
            .child(
                row.a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).key("title-row")),
            )
            .children(second)
            .children(err)
            .when(page, |d| d.child(window_controls::bar()))
            .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Banner))
            .into_any_element()
    }

    /// The mark of the agent the task runs with (`AgentIcon`).
    fn agent_icon(&self, board: &Board, task: &HostItem<Task>) -> AnyElement {
        let config = model::task_config(board, &task.host_id, task);
        let agent = match config.map(|c| c.agent) {
            Some(huntaway_protocol::domain::Agent::Codex) => huntaway_widgets::agent::Agent::Codex,
            Some(huntaway_protocol::domain::Agent::Acp) => huntaway_widgets::agent::Agent::Acp,
            _ => huntaway_widgets::agent::Agent::Claude,
        };
        let model = task
            .model
            .clone()
            .filter(|m| !m.is_empty())
            .or_else(|| task.context.as_ref().and_then(|c| c.model.clone()))
            .unwrap_or_else(|| "default model".into());
        let title = format!(
            "{} · {model} · {}",
            agent.label(),
            config.map_or("Claude's default config".to_string(), |c| format!(
                "{} config",
                c.name
            ))
        );
        huntaway_widgets::agent::agent_icon(agent, &model, 12.)
            .tooltip(huntaway_widgets::tooltip::text(title))
            .into_any_element()
    }

    /// Starts or stops the agent (`run`): Stop while it (or its review, summaries or workflows) runs, Queued while it
    /// waits for its dependencies, Start for one with no session on a host that runs agents.
    fn run_button(&mut self, f: &Frame, cx: &mut Context<Self>) -> Controls {
        let task = &f.task;
        let fx = facts(task);
        let reviewing = task
            .review
            .as_ref()
            .is_some_and(|r| r.state == huntaway_protocol::domain::ReviewState::Running)
            || task
                .summaries
                .iter()
                .any(|s| s.state == huntaway_protocol::domain::SummaryState::Running)
            || crate::workflows::run::workflow_running(f.workflows.as_ref());
        let this = cx.entity();
        let t = task.clone();
        if task.running || reviewing {
            let idle = model::background_idle(task);
            let title = if idle {
                "Stop the agent's run, and the background work it left going with it (the banner above the message field stops just that). The agent is told what stopped with your next message."
            } else if task.running {
                model::stop_title(task)
            } else {
                "Stop the review, the summaries and the task's workflows"
            };
            return Controls::one(move || {
                let this = this.clone();
                let t = t.clone();
                Button::new("stop")
                    .small()
                    .title(title)
                    .child(icon(Icon::Square, 11., theme::fg()))
                    .label(if idle { "Stop all" } else { "Stop" })
                    .on_click(move |_, _, cx| {
                        this.update(cx, |v, cx| {
                            v.run_showing(
                                "Couldn't stop the agent",
                                &t,
                                "tasks.stop",
                                json!({ "id": t.id }),
                                cx,
                            )
                        })
                    })
                    .into_any_element()
            });
        }
        if model::dependency_queued(task) {
            return Controls::one(|| {
                div()
                    .id("queued")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_px(12.)
                    .text_color(theme::muted())
                    .tooltip(huntaway_widgets::tooltip::text(
                        "Its agent starts once the tasks it depends on are merged",
                    ))
                    .child(icon(Icon::Clock, 12., theme::muted()))
                    .child(huntaway_a11y::text("Queued"))
                    .into_any_element()
            });
        }
        let host = f.board.hosts.iter().find(|h| h.id == *task.host_id);
        let agents = host.is_some_and(|h| h.connected && h.agents != Some(false));
        let routine = model::is_routine(task);
        if task.session_id.is_some()
            || !agents
            || fx.assistant
            || routine
            || fx.pens_thread
            || fx.pen_thread
            || fx.stack_thread
            || fx.learning_thread
        {
            return Controls::default();
        }
        Controls::one(move || {
            let this = this.clone();
            let t = t.clone();
            Button::new("start")
                .small()
                .primary()
                .child(icon(Icon::Play, 12., gpui::white()))
                .label("Start")
                .on_click(move |_, _, cx| {
                    this.update(cx, |v, cx| {
                        v.run_showing(
                            "Couldn't start the agent",
                            &t,
                            "tasks.send",
                            json!({ "id": t.id, "text": "" }),
                            cx,
                        );
                        v.select_tab("thread".into(), cx);
                    })
                })
                .into_any_element()
        })
    }

    /// The header's controls: the reminder, the tabs, the browser and desktop buttons, and Start or Stop.
    fn controls(&mut self, f: &Frame, window: &mut Window, cx: &mut Context<Self>) -> Controls {
        let narrow = f.narrow;
        let this = cx.entity();
        let mut out = Controls::default();
        // G3.7: where the profile's assistant runs (`AssistantHostPicker`), when there's a choice.
        if model::is_assistant(&f.task)
            && let Some(p) = f
                .board
                .profiles
                .iter()
                .find(|p| *p.host_id == *f.task.host_id && p.id == f.task.profile_id)
        {
            let (client, board, profile) = (self.client.clone(), f.board.clone(), p.name.clone());
            let me = this.downgrade();
            let on_error = std::rc::Rc::new(move |e: Option<String>, cx: &mut App| {
                let _ = me.update(cx, |v, cx| {
                    v.mark_err = e;
                    cx.notify();
                });
            });
            if crate::assistant::host_picker(&client, &board, &profile, on_error.clone()).is_some()
            {
                out.push(move || {
                    crate::assistant::host_picker(&client, &board, &profile, on_error.clone())
                        .unwrap_or_else(|| div().into_any_element())
                });
            }
        }
        // The reminder's bell (Reminders.tsx's ReminderButton): its menu is G2's.
        let remind = f.task.remind_at.clone();
        out.push(move || match &remind {
            Some(at) => Button::new("reminder")
                .small()
                .title(format!("Reminder: {at}"))
                .child(icon(Icon::Bell, 12., theme::fg()))
                .label("Reminder")
                .into_any_element(),
            None => IconButton::new("reminder", Icon::Bell, 14.)
                .title("Remind me about this later")
                .into_any_element(),
        });
        // HE-112: the subagents, where the key items' column (which lists them) isn't shown.
        let pane = self.browser || self.desktop;
        let doc_shown = model::LABELS.iter().any(|l| model::label_id(*l) == f.shown);
        let side = model::has_side(f.wide, pane, &f.shown, doc_shown, &f.tab)
            && self.extra.as_ref().is_none_or(|e| e.id != f.shown);
        let key_items = side && f.shown != "details" && self.aside.is_none();
        if !key_items && let Some(thread) = self.thread_entity(&f.task, window, cx) {
            let key = format!("{}:{}", f.task.host_id, f.task.id);
            if self.agents_pill.as_ref().is_none_or(|(k, _)| *k != key) {
                let reveal = self.to_thread(cx);
                let pill = cx.new(|cx| crate::thread::agents::AgentsPill::new(thread, reveal, cx));
                self.agents_pill = Some((key, pill));
            }
            if let Some((_, pill)) = &self.agents_pill
                && pill.read(cx).shows(cx)
            {
                let pill = pill.clone();
                out.push(move || pill.clone().into_any_element());
            }
        }
        // G3.5: how full the agent's context is (`ContextPill`), which opens the breakdown.
        if f.task.context.is_some() {
            let key = format!("{}:{}", f.task.host_id, f.task.id);
            if self.context_pill.as_ref().is_none_or(|(k, _)| *k != key) {
                let pill = cx.new(|_| crate::review::context::ContextPill::new());
                self.context_pill = Some((key, pill));
            }
            if let Some((_, pill)) = &self.context_pill {
                let ctx = f.task.context.clone();
                if pill.read(cx).ctx != ctx {
                    pill.update(cx, |p, cx| {
                        p.ctx = ctx;
                        cx.notify();
                    });
                }
                let pill = pill.clone();
                out.push(move || pill.clone().into_any_element());
            }
        }
        let tabs_el = {
            let shown = f.shown.clone();
            let tabs = f.tabs.clone();
            let this = this.clone();
            // G3.5: the review's dot (`ReviewDot`).
            let review_dot = crate::review::review_dot(&f.board, &f.task);
            let labels: Vec<(Tab, f32)> = tabs
                .iter()
                .map(|t| {
                    let label = tab_label(t);
                    (
                        t.clone(),
                        f32::from(text_width(
                            window,
                            &label,
                            theme::SANS,
                            12.,
                            FontWeight::NORMAL,
                        )),
                    )
                })
                .collect();
            move || {
                let mut bar = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(if narrow { 2. } else { 4. }))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme::line())
                    .bg(theme::panel())
                    .p(px(2.));
                for (t, w) in &labels {
                    let active = *t == shown;
                    let this = this.clone();
                    let pick = t.clone();
                    bar = bar.child(
                        div()
                            .id(SharedString::from(format!("tab-{t}")))
                            .child(huntaway_a11y::open(huntaway_a11y::Node::new(
                                huntaway_a11y::Role::Button,
                            )))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.))
                            .rounded(px(6.))
                            .px(px(if narrow { 6. } else { 10. }))
                            .py(px(if narrow { 6. } else { 4. }))
                            .text_px(12.)
                            .line_height(px(18.))
                            .when(active, |d| d.bg(theme::raised()).text_color(theme::fg()))
                            .when(!active, |d| {
                                d.text_color(theme::muted())
                                    .hover(|s| s.text_color(theme::fg()))
                            })
                            .when_some(
                                review_dot.clone().filter(|_| t == "review"),
                                |d, (tone, title)| d.child(crate::review::dot(tone, title)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(px(4.))
                                    // G5.3: a workflow's tab has the workflow icon before its name.
                                    .when(t.starts_with("wf:"), |d| {
                                        d.child(icon(Icon::Workflow, 11., theme::faint()))
                                    })
                                    .child(
                                        div()
                                            .flex_none()
                                            .w(px(*w + 0.001))
                                            .whitespace_nowrap()
                                            .child(SharedString::from(tab_label(t))),
                                    ),
                            )
                            .on_click(move |_, _, cx| {
                                let pick = pick.clone();
                                this.update(cx, |v, cx| v.select_tab(pick, cx))
                            })
                            // A `<button>` of the tab's id (CSS capitalises it), or a workflow tab's name.
                            .a11y(
                                huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                    .key(format!("tab:{t}"))
                                    .text(SharedString::from(
                                        t.strip_prefix("wf:").unwrap_or(t).to_owned(),
                                    ))
                                    .attr(
                                        "class",
                                        if active {
                                            "bg-raised text-fg"
                                        } else {
                                            "text-muted"
                                        },
                                    ),
                            ),
                    );
                }
                bar.into_any_element()
            }
        };
        if narrow {
            // `narrow:order-first`: the tabs lead the phone's row.
            out.items.insert(0, Box::new(tabs_el));
        } else {
            out.push(tabs_el);
        }
        if let Some(tools) = self.tools_group(f, cx) {
            out.items.push(tools);
        }
        let browser = self.browser;
        let b = this.clone();
        out.push(move || {
            let b = b.clone();
            // BrowserButton: an IconButton (28px, its border inside) with `border border-line bg-panel`.
            div()
                .id("browser")
                .flex()
                .flex_none()
                .size(px(if narrow { 36. } else { 28. }))
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line())
                .bg(if browser {
                    theme::raised()
                } else {
                    theme::panel()
                })
                .when(!browser, |d| d.hover(|s| s.bg(white(0.05))))
                .tooltip(huntaway_widgets::tooltip::text(if browser {
                    "Close the browser"
                } else {
                    "The task's browser, beside the thread"
                }))
                .on_click(move |_, _, cx| b.update(cx, |v, cx| v.toggle_browser(cx)))
                .child(icon(
                    Icon::Globe,
                    14.,
                    if browser { theme::fg() } else { theme::muted() },
                ))
                .a11y(pane_node(
                    if browser {
                        "Close the browser"
                    } else {
                        "The task's browser, beside the thread"
                    },
                    browser,
                ))
                .into_any_element()
        });
        // G3.6: the desktop view's button, on a host whose agents may use its desktop.
        if self.desktop_on(&f.task.host_id, cx) {
            let desktop = self.desktop;
            let d = this.clone();
            out.push(move || {
                let d = d.clone();
                pane_button("desktop", Icon::Monitor, desktop, narrow)
                    .tooltip(huntaway_widgets::tooltip::text(if desktop {
                        "Close the desktop view"
                    } else {
                        "What the agent sees on the host's desktop"
                    }))
                    .on_click(move |_, _, cx| d.update(cx, |v, cx| v.toggle_desktop(cx)))
                    .a11y(pane_node(
                        if desktop {
                            "Close the desktop view"
                        } else {
                            "What the agent sees on the host's desktop"
                        },
                        desktop,
                    ))
                    .into_any_element()
            });
        }
        if !narrow {
            let run = self.run_button(f, cx);
            out.items.extend(run.items);
        }
        out
    }

    /// G3.6: the host's terminal tools (Settings → host), each a tab of its own; a dot on those open here.
    fn tools_group(
        &self,
        f: &Frame,
        cx: &mut Context<Self>,
    ) -> Option<Box<dyn Fn() -> AnyElement>> {
        let tools = self.host_tools(f);
        if tools.is_empty() {
            return None;
        }
        let this = cx.entity();
        let tab = f.tab.clone();
        let task_key = format!("{}:{}", f.task.host_id, f.task.id);
        let open: Vec<String> = self
            .open_tools
            .iter()
            .filter(|(k, _)| *k == task_key)
            .map(|(_, t)| t.clone())
            .collect();
        Some(Box::new(move || {
            let mut group = div()
                .id("terminal-tools")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme::line())
                .bg(theme::panel())
                .p(px(2.))
                .tooltip(huntaway_widgets::tooltip::text(
                    "Terminal tools (Settings → host)",
                ));
            for t in &tools {
                let active = tab == terminal::tool_tab(&t.id);
                let is_open = open.contains(&t.id);
                let this = this.clone();
                let tool = t.clone();
                let title: SharedString = if is_open {
                    format!("{} (open)", t.command)
                } else {
                    format!("Open {} in a terminal", t.command)
                }
                .into();
                group = group.child(
                    div()
                        .id(SharedString::from(format!("tool-{}", t.id)))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(6.))
                        .px(px(10.))
                        .py(px(4.))
                        .font_family(theme::MONO)
                        .text_px(12.)
                        .line_height(px(16.))
                        .when(active, |d| d.bg(theme::raised()).text_color(theme::fg()))
                        .when(!active, |d| {
                            d.text_color(theme::muted())
                                .hover(|s| s.text_color(theme::fg()))
                        })
                        .when(is_open, |d| {
                            d.child(
                                div()
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(theme::tw::emerald_400()),
                            )
                        })
                        .child(huntaway_a11y::text(t.name.clone()))
                        .tooltip(huntaway_widgets::tooltip::text(title.clone()))
                        .on_click(move |_, _, cx| {
                            let tool = tool.clone();
                            this.update(cx, |v, cx| v.show_tool(tool, cx))
                        })
                        .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button).title(title)),
                );
            }
            group.into_any_element()
        }))
    }

    fn host_tools(&self, f: &Frame) -> Vec<huntaway_protocol::contracts::TerminalTool> {
        f.board
            .host_settings
            .get(&*f.task.host_id)
            .map(|s| s.terminal_tools.clone())
            .unwrap_or_default()
    }

    fn show_tool(
        &mut self,
        tool: huntaway_protocol::contracts::TerminalTool,
        cx: &mut Context<Self>,
    ) {
        let board = self.client.board().get();
        if let Some(task) = self.task(&board) {
            let k = (format!("{}:{}", task.host_id, task.id), tool.id.clone());
            if !self.open_tools.contains(&k) {
                self.open_tools.push(k);
            }
        }
        self.select_tab(terminal::tool_tab(&tool.id), cx);
    }

    /// Ends a tool's session and closes its tab.
    fn end_tool(&mut self, host: &str, task_id: &str, tool: &str, cx: &mut Context<Self>) {
        let task_key = format!("{host}:{task_id}");
        self.open_tools
            .retain(|(k, t)| !(*k == task_key && t == tool));
        let tab = terminal::tool_tab(tool);
        let pane_key = format!("{task_key}:{tab}");
        self.terminals.retain(|(k, _)| *k != pane_key);
        if self.picked == tab {
            self.picked = "thread".into();
        }
        let client = self.client.clone();
        let (host, payload) = (host.to_owned(), json!({ "task_id": task_id, "tool": tool }));
        cx.spawn(async move |_, _| {
            let _ = client.mutate(&host, "terminal.kill", payload).await;
        })
        .detach();
        cx.notify();
    }

    /// Whether the host lets its agents use its desktop (`useDesktopOn`), read once a host.
    fn desktop_on(&mut self, host: &str, cx: &mut Context<Self>) -> bool {
        if self
            .desktop_status
            .as_ref()
            .is_none_or(|(h, _, _)| h != host)
        {
            let q = crate::desktop::status_query(&self.client, host);
            let changes = q.state.clone();
            let watch = cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                let mut changes = changes.changes();
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            });
            self.desktop_status = Some((host.to_owned(), q, watch));
        }
        self.desktop_status
            .as_ref()
            .is_some_and(|(_, q, _)| crate::desktop::desktop_on(&q.state.get()))
    }

    fn toggle_desktop(&mut self, cx: &mut Context<Self>) {
        if !self.desktop && self.mode == Mode::Panel {
            self.set_panel_expanded(true);
        }
        if !self.desktop && self.browser {
            self.browser = false;
            self.browser_stream = None;
        }
        self.desktop = !self.desktop;
        if !self.desktop {
            self.desktop_pane = None;
        }
        cx.notify();
    }

    fn toggle_browser(&mut self, cx: &mut Context<Self>) {
        if !self.browser && self.mode == Mode::Panel {
            self.set_panel_expanded(true);
        }
        if !self.browser {
            self.desktop = false;
            self.desktop_pane = None;
        }
        self.browser = !self.browser;
        if !self.browser {
            self.browser_stream = None;
        }
        cx.notify();
    }

    /// G3.6: the task's terminal or a tool's, made on its first visit and kept.
    fn terminal_pane(
        &mut self,
        f: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let task = &f.task;
        let key = format!("{}:{}:{}", task.host_id, task.id, f.tab);
        let existing = self
            .terminals
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, p)| p.clone());
        let pane = match existing {
            Some(p) => p,
            None => {
                let tool = f
                    .tab
                    .strip_prefix("tool:")
                    .and_then(|id| self.host_tools(f).into_iter().find(|t| t.id == id));
                // A tool taken out of the host's settings (TaskView.tsx ends what's left of it).
                if f.tab.starts_with("tool:") && tool.is_none() {
                    return div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_px(13.)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(
                            "This terminal tool isn't one of the host's any more.",
                        ))
                        .into_any_element();
                }
                let on_close = tool.as_ref().map(|t| {
                    let this = cx.entity().downgrade();
                    let (host, id, tool) =
                        (task.host_id.to_string(), task.id.clone(), t.id.clone());
                    std::rc::Rc::new(move |_: &mut Window, cx: &mut gpui::App| {
                        let _ = this.update(cx, |v, cx| v.end_tool(&host, &id, &tool, cx));
                    }) as std::rc::Rc<dyn Fn(&mut Window, &mut gpui::App)>
                });
                let client = self.client.clone();
                let (host, id) = (task.host_id.to_string(), task.id.clone());
                let p = cx.new(|cx| {
                    terminal::TerminalPane::new(client, &host, &id, tool, on_close, window, cx)
                });
                self.terminals.push((key, p.clone()));
                p
            }
        };
        if std::mem::take(&mut self.activate) {
            let p = pane.clone();
            window.on_next_frame(move |window, cx| p.update(cx, |p, cx| p.activate(window, cx)));
        }
        pane.into_any_element()
    }

    fn body(&mut self, f: &Frame, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let task = &f.task;
        let pane = self.browser || self.desktop;
        let doc_shown = model::LABELS.iter().any(|l| model::label_id(*l) == f.shown);
        let side = model::has_side(f.wide, pane, &f.shown, doc_shown, &f.tab)
            && self.extra.as_ref().is_none_or(|e| e.id != f.shown);
        let main = self.main_area(f, window, cx);
        let mut body = div().flex().min_h_0().flex_1();
        body = body.child(
            div()
                .min_w_0()
                .flex_1()
                .h_full()
                .when(pane && !f.wide, |d| d.hidden())
                .child(main)
                .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Main)),
        );
        // G3.6: the desktop view, half the width beside the main area (all of it when narrow).
        if self.desktop {
            let key = format!("{}:{}", task.host_id, task.id);
            if self.desktop_pane.as_ref().is_none_or(|(k, _)| *k != key) {
                let closer = cx.entity().downgrade();
                let on_close = std::rc::Rc::new(move |_: &mut Window, cx: &mut gpui::App| {
                    let _ = closer.update(cx, |v, cx| {
                        v.desktop = false;
                        v.desktop_pane = None;
                        cx.notify();
                    });
                });
                let client = self.client.clone();
                let (host, id) = (task.host_id.to_string(), task.id.clone());
                let p = cx
                    .new(|cx| crate::desktop::DesktopPane::new(&client, &host, &id, on_close, cx));
                self.desktop_pane = Some((key, p));
            }
            if let Some((_, p)) = &self.desktop_pane {
                body = body.child(
                    div()
                        .min_w_0()
                        .h_full()
                        .when(f.wide, |d| d.flex_none().w(relative_width(0.5, f.width)))
                        .when(!f.wide, |d| d.flex_1())
                        .child(p.clone()),
                );
            }
        }
        if self.browser {
            let this = cx.entity();
            let close = this.clone();
            if f.wide {
                body = body.child(
                    div()
                        .id("splitter")
                        .w(px(4.))
                        .h_full()
                        .flex_none()
                        .border_l_1()
                        .border_color(theme::line())
                        .cursor_col_resize()
                        .when(self.dragging.is_some(), |d| {
                            d.bg(alpha(theme::accent(), 0.4))
                        })
                        .hover(|s| s.bg(alpha(theme::accent(), 0.4)))
                        .tooltip(huntaway_widgets::tooltip::text(
                            "Drag to resize the browser",
                        ))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            this.update(cx, |v, cx| {
                                v.dragging = v.root.get();
                                cx.notify();
                            })
                        })
                        .on_click(move |e, _, cx| {
                            if e.click_count() >= 2 {
                                close.update(cx, |v, cx| v.set_share(0.5, true, cx))
                            }
                        }),
                );
            }
            let stream_key = format!("{}:{}", task.host_id, task.id);
            // HE-62: in the desktop app, for a task on its host, the app's own browser.
            let local = crate::webview::local(cx, &self.client, &task.host_id);
            if local
                && self
                    .browser_webview
                    .as_ref()
                    .is_none_or(|(k, _)| *k != stream_key)
            {
                let closer = cx.entity().downgrade();
                let on_close = std::rc::Rc::new(move |_: &mut Window, cx: &mut gpui::App| {
                    let _ = closer.update(cx, |v, cx| {
                        v.browser = false;
                        cx.notify();
                    });
                });
                let (client, store) = (self.client.clone(), self.store.clone());
                let (host, id, preview) = (
                    task.host_id.to_string(),
                    task.id.clone(),
                    task.preview_url.clone(),
                );
                let pane = cx.new(|cx| {
                    crate::webview::BrowserWebview::new(
                        client, store, &host, &id, preview, on_close, window, cx,
                    )
                });
                self.browser_webview = Some((stream_key.clone(), pane));
            }
            // G3.6: the host's page, streamed (made when the pane opens, gone when it closes).
            if !local
                && self
                    .browser_stream
                    .as_ref()
                    .is_none_or(|(k, _)| *k != stream_key)
            {
                let closer = cx.entity().downgrade();
                let on_close = std::rc::Rc::new(move |_: &mut Window, cx: &mut gpui::App| {
                    let _ = closer.update(cx, |v, cx| {
                        v.browser = false;
                        v.browser_stream = None;
                        cx.notify();
                    });
                });
                let (client, store) = (self.client.clone(), self.store.clone());
                let (host, id, preview) = (
                    task.host_id.to_string(),
                    task.id.clone(),
                    task.preview_url.clone(),
                );
                let stream = cx.new(|cx| {
                    crate::browser::BrowserStream::new(
                        client, store, &host, &id, preview, on_close, window, cx,
                    )
                });
                self.browser_stream = Some((stream_key.clone(), stream));
            }
            let proxy = f
                .board
                .host_settings
                .get(&*task.host_id)
                .and_then(|s| s.socks_proxy.clone().flatten());
            let pane = match (&self.browser_webview, &self.browser_stream) {
                (Some((k, w)), _) if local && *k == stream_key => {
                    w.update(cx, |w, cx| {
                        w.set_proxy(proxy);
                        w.show(cx)
                    });
                    w.clone().into_any_element()
                }
                (_, Some((_, s))) if !local => s.clone().into_any_element(),
                _ => div().into_any_element(),
            };
            body = body.child(
                div()
                    .min_w_0()
                    .h_full()
                    .when(f.wide, |d| {
                        d.flex_none().w(relative_width(self.share, f.width))
                    })
                    .when(!f.wide, |d| d.flex_1())
                    .child(pane),
            );
        } else if let Some((k, w)) = &self.browser_webview {
            // Closed, the desktop app's page is kept off-screen for its task (another task's view has none).
            if *k == format!("{}:{}", task.host_id, task.id) {
                w.update(cx, |w, _| w.hide());
            } else {
                self.browser_webview = None;
            }
        }
        if side {
            // `<aside>`: beside the Details tab the rest of the details, else the key items (`data-key-items`).
            let mut aside = huntaway_a11y::Node::new(huntaway_a11y::Role::Complementary);
            if f.shown != "details" {
                aside = aside.attr("data-key-items", "");
            }
            let col = if f.shown == "details" {
                self.details_side(task, &f.board, window, cx)
            } else if let Some(aside) = self.aside.clone() {
                // The agent's todo list and subagents first, as the key items have them.
                let thread = self
                    .thread
                    .as_ref()
                    .and_then(|(_, v)| v.clone().downcast::<slots::ThreadPlaceholder>().ok())
                    .and_then(|p| p.read(cx).thread.clone());
                div()
                    .flex()
                    .flex_col()
                    .children(details::todos_section(task))
                    .children(thread.and_then(|t| subagents_section(&t, cx)))
                    .child(aside)
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Complementary)
                            .attr("data-key-items", ""),
                    )
                    .into_any_element()
            } else {
                self.key_items(task, &f.board, window, cx)
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Complementary)
                            .attr("data-key-items", ""),
                    )
                    .into_any_element()
            };
            body = body.child(
                section::scroll_column("side", window, cx, col)
                    .w(px(SIDE_WIDTH))
                    .flex_none()
                    .h_full()
                    .border_l_1()
                    .border_color(theme::line())
                    .bg(alpha(theme::panel(), 0.4))
                    .a11y(aside),
            );
        }
        body.into_any_element()
    }

    /// The task's thread (G3.2), made with the Thread tab's view as the task is first drawn whatever its tab: the
    /// subagents beside it and in the header read it (HE-112), as React's `useThreadModel` does.
    pub(crate) fn thread_entity(
        &mut self,
        task: &HostItem<Task>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<crate::thread::ThreadView>> {
        let key = format!("{}:{}", task.host_id, task.id);
        if self.thread.as_ref().is_none_or(|(k, _)| *k != key) {
            let v = thread_view(
                &self.client,
                self.router.clone(),
                &task.host_id,
                task,
                window,
                cx,
            );
            self.thread = Some((key, v));
        }
        self.thread
            .as_ref()
            .and_then(|(_, v)| v.clone().downcast::<slots::ThreadPlaceholder>().ok())
            .and_then(|p| p.read(cx).thread.clone())
    }

    /// What picking a subagent does first: shows the Thread tab.
    pub(crate) fn to_thread(&self, cx: &mut Context<Self>) -> crate::thread::agents::OnPick {
        let me = cx.entity().downgrade();
        std::rc::Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = me.update(cx, |v, cx| v.select_tab("thread".into(), cx));
        })
    }

    /// The tab's content in the main area, with the composer under every tab but the thread (whose own it is).
    fn main_area(&mut self, f: &Frame, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let task = &f.task;
        if let Some(e) = &self.extra
            && e.id == f.shown
        {
            return e.content.clone().into_any_element();
        }
        if f.shown == "objectives"
            && let Some(aside) = self.aside.clone()
        {
            return section::scroll_column("objectives", window, cx, aside.into_any_element())
                .size_full()
                .into_any_element();
        }
        if f.shown == "thread" {
            self.thread_entity(task, window, cx);
            // G3.5: the summaries over the composer, on a task with the board's reviews (its Review tab).
            let reviews = f.tabs.iter().any(|t| t == "review");
            if let Some(p) = self
                .thread
                .as_ref()
                .and_then(|(_, v)| v.clone().downcast::<slots::ThreadPlaceholder>().ok())
                && p.read(cx).reviews != reviews
            {
                p.update(cx, |p, cx| {
                    p.reviews = reviews;
                    cx.notify();
                });
            }
            let thread = self
                .thread
                .as_ref()
                .map(|(_, v)| v.clone())
                .into_any_element_or_empty();
            // `WithHeldChoice`: where its merge goes, over the thread, while it's held.
            return match self.held_choice_over(task, &f.board, cx) {
                Some(choice) => div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .min_h_0()
                    .child(choice)
                    .child(div().min_h_0().flex_1().child(thread))
                    .into_any_element(),
                None => thread,
            };
        }
        // G3.6: a terminal tab has the terminal alone (TabContent draws nothing, so no composer either).
        if model::is_terminal_tab(&f.tab) {
            return self.terminal_pane(f, window, cx);
        }
        // R7.2/G3.5: a label's document draws its own composer, floating over its foot (Document.tsx).
        if matches!(f.tab.as_str(), "plan" | "artifact" | "diagram") {
            return slots::tab_view(self, &f.tab, task, window, cx);
        }
        let content: AnyElement = if f.shown == "details" {
            self.details_tab(task, &f.board, f.wide, window, cx)
        } else {
            slots::tab_view(self, &f.tab, task, window, cx)
        };
        let key = format!("{}:{}", task.host_id, task.id);
        if self.composer.as_ref().is_none_or(|(k, _)| *k != key) {
            let v = composer_view(
                &self.client,
                &task.host_id,
                task,
                composer_placeholder(task),
                window,
                cx,
            );
            self.composer = Some((key, v));
        }
        let composer = self.composer.as_ref().map(|(_, v)| v.clone());
        div()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .child(div().min_h_0().flex_1().child(content))
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(theme::line())
                    .pt(px(if f.narrow { 8. } else { 12. }))
                    .children(composer),
            )
            .into_any_element()
    }

    fn set_share(&mut self, share: f32, save: bool, cx: &mut Context<Self>) {
        self.share = clamp_share(share);
        if save && let Some(s) = &self.store {
            BROWSER_SHARE.set(s, Some(&self.share.to_string()));
        }
        cx.notify();
    }

    /// While the browser's bar is dragged: a cover over the view that takes the pointer's moves (the browser pane would
    /// otherwise), moving the share, until the button is let go.
    fn drag_cover(&self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let up = this.clone();
        div()
            .id("drag-cover")
            .absolute()
            .inset_0()
            .cursor_col_resize()
            .occlude()
            .on_mouse_move(move |e, _, cx| {
                let share = f32::from(bounds.right() - e.position.x) / f32::from(bounds.size.width);
                this.update(cx, |v, cx| v.set_share(share, false, cx));
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                up.update(cx, |v, cx| {
                    v.dragging = None;
                    let share = v.share;
                    v.set_share(share, true, cx);
                })
            })
            .into_any_element()
    }
}

/// `width: <share * 100>%` of the body, as whole pixels of the measured width (GPUI has no percentage of a parent
/// for a flex item's basis that leaves the rest to `flex-1`).
fn relative_width(share: f32, width: Option<f32>) -> Pixels {
    px(width.map_or(400., |w| (w * share).round()))
}

/// A tab's name as its button shows it (`capitalize`, a workflow's without its prefix).
fn tab_label(t: &str) -> String {
    if let Some(l) = t.strip_prefix("wf:") {
        return l.to_owned();
    }
    let mut c = t.chars();
    match c.next() {
        Some(first) => first.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The header's controls, made again for the row they're drawn in.
#[derive(Default)]
pub(crate) struct Controls {
    items: Vec<Box<dyn Fn() -> AnyElement>>,
}

impl Controls {
    fn one(f: impl Fn() -> AnyElement + 'static) -> Self {
        let mut c = Self::default();
        c.push(f);
        c
    }
    fn push(&mut self, f: impl Fn() -> AnyElement + 'static) {
        self.items.push(Box::new(f));
    }
    fn clone_for_row(&self) -> Vec<AnyElement> {
        self.items.iter().map(|f| f()).collect()
    }
    fn into_elements(self) -> Vec<AnyElement> {
        self.clone_for_row()
    }
}

trait OrEmpty {
    fn into_any_element_or_empty(self) -> AnyElement;
}

impl OrEmpty for Option<AnyView> {
    fn into_any_element_or_empty(self) -> AnyElement {
        match self {
            Some(v) => v.into_any_element(),
            None => div().into_any_element(),
        }
    }
}

/// BrowserButton and DesktopButton: an IconButton (28px, its border inside) with `border border-line bg-panel`, raised
/// while its pane is open.
/// BrowserButton's and DesktopButton's `<button title aria-pressed>`.
fn pane_node(title: &'static str, open: bool) -> huntaway_a11y::Node {
    huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
        .title(title)
        .pressed(open)
}

fn pane_button(
    id: &'static str,
    glyph: Icon,
    open: bool,
    narrow: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .size(px(if narrow { 36. } else { 28. }))
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(if open {
            theme::raised()
        } else {
            theme::panel()
        })
        .when(!open, |d| d.hover(|s| s.bg(white(0.05))))
        .child(icon(
            glyph,
            14.,
            if open { theme::fg() } else { theme::muted() },
        ))
}
