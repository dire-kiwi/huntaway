//! In place of a project's board while its folder can't have worktrees yet (task/WorktreeSetup.tsx, HE-141): what's
//! missing, and the project's setup thread (`projects.setupThread`), whose agent helps get it ready. The folder is
//! looked at again every 3 s and when a turn of the thread ends (`projects.get` reads it from disk, and the host's
//! `project` event brings the change); once it's ready, the board comes back with the thread's task on it.

use std::time::Duration;

use gpui::{
    AnyView, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::board::HostItem;
use huntaway_client::route::{Route, Router};
use huntaway_editor::{InputStyle, TextArea, TextInput};
use huntaway_protocol::domain::{Project, TaskKind};
use huntaway_widgets::controls::{Button, IconButton, MenuButton, submit_keys};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, icon};
use serde_json::json;

/// Whether a project's board waits for its folder (`needsWorktreeSetup`): it uses worktrees, and isn't a git
/// repository with a commit.
pub fn needs_worktree_setup(p: &Project) -> bool {
    p.use_worktrees && !(p.is_git && p.has_commits)
}

/// How often the folder is looked at again while it isn't ready.
const RECHECK: Duration = Duration::from_secs(3);

pub struct WorktreeSetup {
    client: Client,
    router: Option<Router>,
    host: String,
    project_id: String,
    /// What to tell the setup thread's agent first.
    text: Entity<TextInput>,
    focus: FocusHandle,
    busy: bool,
    /// Turning worktrees off.
    leaving: bool,
    checking: bool,
    err: Option<String>,
    /// The setup thread, once there's one.
    thread: Option<(String, AnyView)>,
    /// Whether its agent was running when last drawn (a turn's end looks again).
    running: bool,
    _recheck: gpui::Task<()>,
}

impl WorktreeSetup {
    pub fn new(
        client: Client,
        router: Option<Router>,
        host: String,
        project_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = cx.new(|cx| {
            let mut style = InputStyle::textarea();
            style.min_lines = 3;
            TextArea::new(window, cx)
                .with_style(style)
                .with_placeholder("Anything it should know first? (optional) E.g. which files to leave out, the branch name, or the GitHub repository to use")
        });
        // `autoFocus`.
        text.update(cx, |t, cx| t.focus(window, cx));
        let recheck = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RECHECK).await;
                if this.update(cx, |v, cx| v.recheck(cx)).is_err() {
                    return;
                }
            }
        });
        Self {
            client,
            router,
            host,
            project_id,
            text,
            focus: cx.focus_handle(),
            busy: false,
            leaving: false,
            checking: false,
            err: None,
            thread: None,
            running: false,
            _recheck: recheck,
        }
    }

    /// `projects.get`, which reads the folder from disk: its event brings the change.
    fn recheck(&self, cx: &mut Context<Self>) {
        let (client, host, id) = (
            self.client.clone(),
            self.host.clone(),
            self.project_id.clone(),
        );
        cx.spawn(async move |_, _| {
            let _ = client
                .mutate(&host, "projects.get", json!({ "id": id }))
                .await;
        })
        .detach();
    }

    fn check_again(&mut self, cx: &mut Context<Self>) {
        self.checking = true;
        cx.notify();
        let (client, host, id) = (
            self.client.clone(),
            self.host.clone(),
            self.project_id.clone(),
        );
        cx.spawn(async move |this, cx| {
            let _ = client
                .mutate(&host, "projects.get", json!({ "id": id }))
                .await;
            this.update(cx, |v, cx| {
                v.checking = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn without_worktrees(&mut self, cx: &mut Context<Self>) {
        self.leaving = true;
        self.err = None;
        cx.notify();
        let (client, host, id) = (
            self.client.clone(),
            self.host.clone(),
            self.project_id.clone(),
        );
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(
                    &host,
                    "projects.update",
                    json!({ "id": id, "patch": { "use_worktrees": false } }),
                )
                .await;
            if let Err(e) = r {
                this.update(cx, |v, cx| {
                    v.err = Some(crate::task::model::error_text(&e).unwrap_or_default());
                    v.leaving = false;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.err = None;
        cx.notify();
        let message = self.text.read(cx).text();
        let (client, host, id) = (
            self.client.clone(),
            self.host.clone(),
            self.project_id.clone(),
        );
        // The project's event brings its `setup_task_id`, and the thread shows in place of this.
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(
                    &host,
                    "projects.setupThread",
                    json!({ "id": id, "message": message }),
                )
                .await;
            if let Err(e) = r {
                this.update(cx, |v, cx| {
                    v.err = Some(crate::task::model::error_text(&e).unwrap_or_default());
                    v.busy = false;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }
}

impl Focusable for WorktreeSetup {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for WorktreeSetup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.client.board().with(|b| b.clone());
        let Some(project): Option<HostItem<Project>> = board
            .projects
            .iter()
            .find(|p| *p.host_id == *self.host && p.id == self.project_id)
            .cloned()
        else {
            return div().into_any_element();
        };
        let task = project
            .setup_task_id
            .as_ref()
            .and_then(|id| board.tasks.get(id))
            .cloned();
        // As soon as a turn ends, rather than at the next look.
        let running = task.as_ref().is_some_and(|t| t.running);
        if self.running && !running {
            self.recheck(cx);
        }
        self.running = running;
        let task_count = board
            .tasks
            .values()
            .filter(|t| {
                t.project_id.as_deref() == Some(project.id.as_str())
                    && *t.host_id == *self.host
                    && t.kind == TaskKind::Task
            })
            .count();
        let missing = if !project.is_git {
            "isn't a git repository yet"
        } else {
            "is a git repository with no commits yet"
        };
        let host_name = (board.hosts.len() > 1)
            .then(|| {
                board
                    .hosts
                    .iter()
                    .find(|h| h.id == *self.host)
                    .map(|h| h.name.clone())
            })
            .flatten();
        let this = cx.entity().downgrade();

        let router = self.router.clone();
        let pid = project.id.clone();
        let header = div()
            .flex()
            .flex_none()
            .h(px(48.))
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(20.))
            .child(MenuButton::new(|_, _, cx| crate::app::open_drawer(cx)))
            .child(icon(Icon::FolderGit2, 16., theme::muted()))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_none()
                            .text_px(14.)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(huntaway_a11y::text(project.name.clone()))
                            .a11y(Node::new(Role::Heading(1))),
                    )
                    .child(
                        div()
                            .truncate()
                            .mono()
                            .text_px(11.5)
                            .text_color(theme::faint())
                            .when_some(host_name, |d, h| {
                                d.child(
                                    div()
                                        .mr(px(6.))
                                        .font_family(theme::SANS)
                                        .text_color(theme::muted())
                                        .child(huntaway_a11y::text(format!("{h} ·"))),
                                )
                            })
                            .child(huntaway_a11y::text(project.repo_path.clone())),
                    ),
            )
            .child(
                div().ml_auto().flex().items_center().gap(px(6.)).child(
                    IconButton::new("project-settings", Icon::Settings2, 15.)
                        .title("Project settings")
                        .on_click(move |_, _, _| {
                            if let Some(r) = &router {
                                r.go(&Route::ProjectSettings {
                                    project_id: pid.clone(),
                                    tab: None,
                                });
                            }
                        }),
                ),
            )
            .children(window_controls::bar_end(20.));

        let (w1, w2) = (this.clone(), this.clone());
        let banner = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_x(px(12.))
            .gap_y(px(6.))
            .border_b_1()
            .border_color(theme::line())
            .bg(alpha(tw::amber_500(), 0.06))
            .px(px(20.))
            .py(px(10.))
            .text_px(12.5)
            .child(icon(Icon::GitBranch, 14., tw::amber_300()))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_color(theme::muted())
                    .child(
                        div()
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text(format!("The project's folder {missing}."))),
                    )
                    .child(huntaway_a11y::text(format!(
                        "Each task gets its own git worktree and branch, so its tasks wait until the folder is a git repository with a commit to branch from. The board comes back once it is.{}",
                        match task_count {
                            0 => String::new(),
                            1 => " Its task is kept until then.".into(),
                            n => format!(" Its {n} tasks are kept until then."),
                        }
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Button::new("check-again")
                            .small()
                            .ghost()
                            .disabled(self.checking)
                            .title("Look at the folder again")
                            .icon(Icon::RefreshCw, 13.)
                            .label("Check again")
                            .on_click(move |_, _, cx| {
                                w1.update(cx, |v, cx| v.check_again(cx)).ok();
                            }),
                    )
                    .child(
                        Button::new("without-worktrees")
                            .small()
                            .disabled(self.leaving)
                            .title("Tasks work in the project's folder itself, one at a time. You can turn worktrees back on in the project's settings.")
                            .label("Use without worktrees")
                            .on_click(move |_, _, cx| {
                                w2.update(cx, |v, cx| v.without_worktrees(cx)).ok();
                            }),
                    ),
            )
            .a11y(Node::new(Role::Generic).attr("data-worktree-setup", ""));

        let main: gpui::AnyElement = match &task {
            Some(t) => {
                // Made again once its agent has run: the thread view shows the thread of a task that has.
                let key = format!(
                    "{}:{}:{}",
                    t.host_id,
                    t.id,
                    t.running || t.session_id.is_some()
                );
                if self.thread.as_ref().is_none_or(|(k, _)| *k != key) {
                    let v = crate::task::thread_view(
                        &self.client,
                        self.router.clone(),
                        &t.host_id,
                        t,
                        window,
                        cx,
                    );
                    self.thread = Some((key, v));
                }
                self.thread
                    .as_ref()
                    .map(|(_, v)| v.clone().into_any_element())
                    .unwrap_or_else(|| div().into_any_element())
            }
            None => {
                let (w, w2) = (this.clone(), this.clone());
                div()
                    .id("start-setup")
                    .size_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .mx_auto()
                            .w_full()
                            .max_w(px(672.))
                            .flex()
                            .flex_col()
                            .gap(px(16.))
                            .px(px(20.))
                            .py(px(40.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_px(15.)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(huntaway_a11y::text(format!(
                                                "Get {} ready for worktrees",
                                                project.name
                                            )))
                                            .a11y(Node::new(Role::Heading(2))),
                                    )
                                    .child(
                                        div()
                                            .text_px(13.)
                                            .text_color(theme::muted())
                                            .child(huntaway_a11y::text(format!(
                                                "{} {missing}. An agent can help: it looks at what's in the folder, makes it a git repository with a .gitignore for what shouldn't be committed, makes the first commit and, if you want, puts it on GitHub. It asks you before anything that's hard to undo.",
                                                project.repo_path
                                            ))),
                                    ),
                            )
                            .child(
                                div()
                                    .on_key_down(move |e: &KeyDownEvent, _, cx| {
                                        let k = &e.keystroke;
                                        if k.key == "enter" && (k.modifiers.control || k.modifiers.platform) {
                                            cx.stop_propagation();
                                            w.update(cx, |v, cx| v.start(cx)).ok();
                                        }
                                    })
                                    .child(self.text.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_px(11.5)
                                            .text_color(theme::faint())
                                            .child(huntaway_a11y::text(submit_keys())),
                                    )
                                    .child(
                                        Button::new("start-setup-thread")
                                            .primary()
                                            .disabled(self.busy)
                                            .icon(Icon::Play, 13.)
                                            .label("Start setup thread")
                                            .on_click(move |_, _, cx| {
                                                w2.update(cx, |v, cx| v.start(cx)).ok();
                                            }),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(banner)
            .when_some(self.err.clone(), |d, e| {
                d.child(
                    div()
                        .flex_none()
                        .border_b_1()
                        .border_color(theme::line())
                        .px(px(20.))
                        .py(px(8.))
                        .text_px(12.)
                        .text_color(tw::red_400())
                        .child(huntaway_a11y::text(e)),
                )
            })
            .child(
                div()
                    .min_h_0()
                    .flex_1()
                    .child(main)
                    .a11y(Node::new(Role::Main)),
            )
            .into_any_element()
    }
}

impl WorktreeSetup {
    /// The view for `project` (kept by the page while it's shown).
    pub fn keyed(
        client: &Client,
        router: Option<Router>,
        project: &HostItem<Project>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> Entity<WorktreeSetup> {
        let key = SharedString::from(format!("worktree-setup:{}:{}", project.host_id, project.id));
        let (client, host, id) = (
            client.clone(),
            project.host_id.to_string(),
            project.id.clone(),
        );
        window.use_keyed_state(key, cx, move |window, cx| {
            WorktreeSetup::new(client, router, host, id, window, cx)
        })
    }
}
