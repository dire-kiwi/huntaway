//! Learning (HE-141, G4.3): apps/web's `components/learning/` in GPUI. The Learn pages ([`LearnPage`], a project's or a
//! profile's subjects), a subject's page ([`subject::SubjectPage`]: its thread with its objectives beside it, and its
//! guide as a tab), the guide ([`guide::GuideView`]: its pages, Markdown with the board's fences, questions asked in
//! place) with its code editors ([`editor::EditorBlock`], huntaway-editor's `CodeEditor` in place of Monaco) and their
//! language servers ([`lsp`]). Everything is behind the `learning` experiment, as on the React page.
//!
//! What isn't done: New subject's two model pickers (the thread's and the guide's: the subject takes the defaults), the
//! subject's "Guide and questions" model picker, an editor's diagnostics in a hover over the line number, Mermaid
//! natively (the web build draws it with mermaid.js, see [`set_mermaid`]).

pub mod editor;
pub mod guide;
pub mod lsp;
pub mod new_subject;
pub mod subject;
pub mod text;
pub mod thread;

use std::cell::RefCell;
use std::rc::Rc;

use futures::future::LocalBoxFuture;
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, Hsla, IntoElement, ParentElement, Render,
    SharedString, Styled, Task, Window, div, prelude::*, px, relative,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::board::Board;
use huntaway_client::query::{Query, QueryOptions};
use huntaway_client::route::Route;
use huntaway_protocol::contracts::LearningSubject;
use huntaway_widgets::controls::{Button, MenuButton};
use huntaway_widgets::help::Help;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use crate::app::{AppState, error_text};
use text::{docs_route, level_said, levels_text, status_said, subject_route};

/// Opens a page of a subject's guide, by its path.
pub type OnPage = Rc<dyn Fn(&str, &mut App)>;

/// Draws a Mermaid diagram's source as an image: the PNG's bytes and its size in CSS pixels, or why it couldn't. The web
/// build sets it (rust/web: mermaid.js in the page); without it a diagram shows its source.
pub type MermaidRenderer =
    Rc<dyn Fn(String) -> LocalBoxFuture<'static, Result<(Vec<u8>, f32, f32), String>>>;

thread_local! {
    static MERMAID: RefCell<Option<MermaidRenderer>> = const { RefCell::new(None) };
}

/// Sets what draws Mermaid diagrams (rust/web's mermaid.js glue).
pub fn set_mermaid(r: MermaidRenderer) {
    MERMAID.with(|m| *m.borrow_mut() = Some(r));
}

pub(crate) fn mermaid() -> Option<MermaidRenderer> {
    MERMAID.with(|m| m.borrow().clone())
}

/// Whether a host has the `learning` experiment on (`hostHasExperiment`).
pub fn host_learns(board: &Board, host: &str) -> bool {
    board
        .host_settings
        .get(host)
        .and_then(|s| s.experiments.as_ref())
        .is_some_and(|e| e.iter().any(|x| x == "learning"))
}

/// The `learning` experiment, on the page's own host.
pub fn learning_on(board: &Board) -> bool {
    board.experiments().iter().any(|e| e == "learning")
}

/// LearnFrame's header: the menu (narrow), the crumb, "/ 🎓 Learn", its help and an action at the end.
pub(crate) fn header(
    app: &Entity<AppState>,
    narrow: bool,
    crumb: AnyElement,
    title: AnyElement,
    action: Option<AnyElement>,
) -> Div {
    let app = app.clone();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .h(px(48.))
        .px(px(if narrow { 12. } else { 20. }))
        .border_b_1()
        .border_color(theme::line())
        .when(narrow, |d| {
            d.child(MenuButton::new(move |_, _, cx| {
                app.update(cx, |a, cx| {
                    a.drawer_open = true;
                    cx.notify();
                })
            }))
        })
        .child(crumb)
        .child(
            div()
                .text_color(theme::faint())
                .text_px(14.)
                .child(huntaway_a11y::text("/")),
        )
        .child(title)
        .children(action.map(|a| div().ml_auto().child(a).child(window_controls::no_drag())))
        .children(window_controls::bar_end(20.))
}

/// A crumb: a link back, muted until hovered.
pub(crate) fn crumb(
    id: &'static str,
    label: impl Into<SharedString>,
    app: &Entity<AppState>,
    to: Route,
) -> AnyElement {
    let app = app.clone();
    div()
        .id(id)
        .text_px(12.5)
        .line_height(px(18.75))
        .text_color(theme::muted())
        .hover(|s| s.text_color(theme::fg()))
        .cursor_pointer()
        .on_click(move |_, _, cx| app.update(cx, |a, cx| a.go(&to, cx)))
        .child(label.into())
        .child(window_controls::no_drag())
        .into_any_element()
}

/// The page's "🎓 Learn" with its help.
fn learn_title() -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_px(14.)
                .line_height(px(20.))
                .semibold()
                .child(icon(Icon::GraduationCap, 15., theme::accent()))
                .child(huntaway_a11y::text("Learn")),
        )
        .child(Help::new("learn-help", "Learn").child(
            huntaway_a11y::text("An agent teaches you one subject, then questions you on it, one question at a time, until the board's rule says you know it. A subject is a part of a project, where each answer is checked against the code, or anything else you'd like to learn (from the profile's Learn page), where it's checked against sources the agent reads. Each subject has its own thread and record, so you can stop and carry on later, and learn several at once."),
        ))
        .into_any_element()
}

/// A dashed box with a word in it (an empty list, the experiment off).
pub(crate) fn dashed(children: impl IntoIterator<Item = AnyElement>) -> Div {
    div()
        .rounded(px(12.))
        .border_1()
        .border_dashed()
        .border_color(theme::line())
        .p(px(24.))
        .text_px(13.)
        .line_height(px(19.5))
        .text_color(theme::muted())
        .text_center()
        .children(children)
}

/// "Learning is an experiment. Switch it on in Settings → Experiments."
fn experiment_off(app: &Entity<AppState>) -> AnyElement {
    let app = app.clone();
    dashed([div()
        .flex()
        .justify_center()
        .flex_wrap()
        .child(huntaway_a11y::text(
            "Learning is an experiment. Switch it on in\u{a0}",
        ))
        .child(
            div()
                .id("to-experiments")
                .text_color(theme::accent())
                .hover(|s| s.underline())
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    app.update(cx, |a, cx| {
                        a.go(
                            &Route::Settings {
                                tab: Some("experiments".into()),
                            },
                            cx,
                        )
                    })
                })
                .child(huntaway_a11y::text("Settings → Experiments")),
        )
        .child(huntaway_a11y::text("."))
        .into_any_element()])
    .into_any_element()
}

/// Why a host hasn't Learning, and what gives it.
const WHY_WITHOUT: &str = "It's switched off there (its Settings → Experiments), or its Huntaway is older than Learning and needs an update.";

/// The bar of a subject's objectives by level, solid first (`LevelBar`).
pub(crate) fn level_bar(levels: &huntaway_protocol::contracts::LevelCounts) -> Div {
    let total = (levels.solid + levels.shaky + levels.new) as f32;
    let mut bar = div()
        .flex()
        .h(px(6.))
        .overflow_hidden()
        .rounded_full()
        .bg(white(0.06));
    if total > 0. {
        for (l, n) in [
            ("solid", levels.solid),
            ("shaky", levels.shaky),
            ("new", levels.new),
        ] {
            bar = bar.child(
                div()
                    .h_full()
                    .w(relative(n as f32 / total))
                    .bg(level_said(l).3),
            );
        }
    }
    bar
}

/// A small pill (`rounded px-1.5 py-0.5 text-[11px]`).
pub(crate) fn pill(text: impl Into<SharedString>, bg: Hsla, color: Hsla) -> Div {
    div()
        .flex_none()
        .rounded(px(4.))
        .px(px(6.))
        .py(px(2.))
        .text_px(11.)
        .line_height(px(16.5))
        .bg(bg)
        .text_color(color)
        .child(huntaway_a11y::text(text.into()))
}

/// "Last sat 5m ago", or "Not sat yet".
pub(crate) fn last_sat(s: &LearningSubject, now: i64) -> String {
    match s
        .last_asked_at
        .as_deref()
        .and_then(crate::model::parse_time)
    {
        Some(t) => format!("Last sat {}", huntaway_widgets::time::time_ago(t, now)),
        None => "Not sat yet".into(),
    }
}

/// Whose subjects are read: a project's or a profile's, on its host.
#[derive(Clone, Debug, PartialEq)]
struct Source {
    host: String,
    project: bool,
    id: String,
}

/// What the page is of.
#[derive(Clone, Debug, PartialEq)]
pub enum Of {
    Project(String),
    Profile(String),
}

/// `/p/<project>/learn` (`ProjectLearnPage`) and `/profile/<name>/learn` (`ProfileLearnPage`): the subjects, each
/// with its levels, when it was last sat, its guide, its status and Continue. New subject is here.
pub struct LearnPage {
    app: Entity<AppState>,
    client: Client,
    pub of: Of,
    /// Each source's subjects, with its host.
    queries: Vec<(Source, Query)>,
    adding: Option<Entity<new_subject::NewSubject>>,
    on_drawn: Option<Box<dyn FnOnce()>>,
    _follow: Vec<Task<()>>,
}

impl LearnPage {
    pub fn new(app: Entity<AppState>, client: Client, of: Of, cx: &mut Context<Self>) -> Self {
        let follow = cx.observe(&app, |this, _, cx| {
            this.read(cx);
            cx.notify();
        });
        let mut page = Self {
            app,
            client,
            of,
            queries: vec![],
            adding: None,
            on_drawn: None,
            _follow: vec![],
        };
        page.read(cx);
        std::mem::forget(follow);
        page
    }

    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    pub fn set_of(&mut self, of: Of, cx: &mut Context<Self>) {
        if self.of != of {
            self.of = of;
            self.adding = None;
            self.read(cx);
            cx.notify();
        }
    }

    /// The sources the page reads now.
    fn sources(&self, cx: &App) -> Vec<Source> {
        let board = &self.app.read(cx).board;
        match &self.of {
            Of::Project(id) => board
                .projects
                .iter()
                .find(|p| &p.id == id)
                .filter(|p| host_learns(board, &p.host_id))
                .map(|p| {
                    vec![Source {
                        host: p.host_id.to_string(),
                        project: true,
                        id: p.id.clone(),
                    }]
                })
                .unwrap_or_default(),
            Of::Profile(name) => board
                .profiles
                .iter()
                .filter(|p| &p.name == name && host_learns(board, &p.host_id))
                .map(|p| Source {
                    host: p.host_id.to_string(),
                    project: false,
                    id: p.id.clone(),
                })
                .collect(),
        }
    }

    /// Holds a query for each source (made again when the sources change).
    fn read(&mut self, cx: &mut Context<Self>) {
        let sources = self.sources(cx);
        if !learning_on(&self.app.read(cx).board) {
            self.queries.clear();
            return;
        }
        if self.queries.iter().map(|(s, _)| s).eq(sources.iter()) {
            return;
        }
        self.queries = sources
            .into_iter()
            .map(|s| {
                let payload = if s.project {
                    json!({ "project_id": s.id })
                } else {
                    json!({ "profile_id": s.id })
                };
                let q = self.client.query(
                    &s.host,
                    "learning.subjects",
                    payload,
                    QueryOptions::default(),
                );
                (s, q)
            })
            .collect();
        self._follow = self
            .queries
            .iter()
            .map(|(_, q)| {
                let state = q.state.clone();
                cx.spawn(async move |this, cx| {
                    use futures::StreamExt;
                    let mut changes = state.changes();
                    while changes.next().await.is_some() {
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                })
            })
            .collect();
    }

    fn open_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let board = self.app.read(cx).board.clone();
        let (projects, profiles) = match &self.of {
            Of::Project(id) => (
                board
                    .projects
                    .iter()
                    .filter(|p| &p.id == id)
                    .cloned()
                    .collect(),
                vec![],
            ),
            Of::Profile(name) => {
                let own: Vec<_> = board
                    .profiles
                    .iter()
                    .filter(|p| &p.name == name && host_learns(&board, &p.host_id))
                    .cloned()
                    .collect();
                let projects = board
                    .projects
                    .iter()
                    .filter(|p| {
                        own.iter()
                            .any(|o| o.host_id == p.host_id && o.id == p.profile_id)
                    })
                    .cloned()
                    .collect();
                (projects, own)
            }
        };
        let this = cx.entity().downgrade();
        let (app, client) = (self.app.clone(), self.client.clone());
        self.adding = Some(cx.new(|cx| {
            new_subject::NewSubject::new(
                app,
                client,
                projects,
                profiles,
                Rc::new(move |cx: &mut App| {
                    let _ = this.update(cx, |p, cx| {
                        p.adding = None;
                        cx.notify();
                    });
                }),
                window,
                cx,
            )
        }));
        cx.notify();
    }

    fn row(&self, host: &str, s: &LearningSubject, with_project: bool, cx: &App) -> AnyElement {
        let a = self.app.read(cx);
        let board = &a.board;
        let now = a.now();
        let thread = s.task_id.as_ref().and_then(|t| board.tasks.get(t));
        let project = s.project_id.as_ref().and_then(|p| {
            board
                .projects
                .iter()
                .find(|x| &*x.host_id == host && &x.id == p)
        });
        let profile = crate::model::profile_of(board, host, &s.profile_id);
        let (status, status_bg, status_fg) = status_said(s.status);
        let asks = thread
            .is_some_and(|t| t.status == huntaway_protocol::contracts::Status::NeedsAttention);
        let open = {
            let (app, pid, prof, id) = (
                self.app.clone(),
                s.project_id.clone(),
                profile.clone(),
                s.id.clone(),
            );
            move |guide: Option<&str>, cx: &mut App| {
                if pid.is_some() || prof.is_some() {
                    let r = subject_route(pid.as_deref(), prof.as_deref(), &id, guide);
                    app.update(cx, |a, cx| a.go(&r, cx));
                }
            }
        };
        let open = Rc::new(open);
        let id = SharedString::from(format!("subject-{host}-{}", s.id));
        let o1 = open.clone();
        let o2 = open.clone();
        let o3 = open.clone();
        let guide_at = s.guide_at.clone().flatten();
        let docs = s.guide.clone();
        let (app, profile_id) = (self.app.clone(), s.profile_id.clone());
        div()
            .rounded(px(12.))
            .border_1()
            .border_color(theme::line())
            .bg(alpha(theme::panel(), 0.6))
            .p(px(16.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("{id}-name")))
                                            .min_w_0()
                                            .truncate()
                                            .text_px(14.)
                                            .line_height(px(21.))
                                            .semibold()
                                            .text_color(theme::fg())
                                            .hover(|s| s.underline())
                                            .cursor_pointer()
                                            .on_click(move |_, _, cx| o1(None, cx))
                                            .child(s.name.clone())
                                            .a11y(huntaway_a11y::button(s.name.clone())),
                                    )
                                    .child(pill(status, status_bg, status_fg))
                                    .when(thread.is_some_and(|t| t.running), |d| {
                                        d.child(huntaway_widgets::status::running_dot())
                                    })
                                    .when(asks, |d| {
                                        d.child(pill(
                                            "A question is waiting",
                                            alpha(gpui::rgb(0xf59e0b), 0.15),
                                            tw::amber_300().into(),
                                        ))
                                    }),
                            )
                            .when(with_project, |d| {
                                d.child(
                                    div()
                                        .mt(px(2.))
                                        .text_px(12.)
                                        .line_height(px(18.))
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(if s.project_id.is_none() {
                                            "No project".to_string()
                                        } else {
                                            project.map(|p| p.name.clone()).unwrap_or_default()
                                        })),
                                )
                            })
                            .when(!s.scope.is_empty(), |d| {
                                d.child(
                                    div()
                                        .mt(px(4.))
                                        .text_px(12.5)
                                        .line_height(px(18.75))
                                        .text_color(theme::muted())
                                        .line_clamp(2)
                                        .child(huntaway_a11y::text(s.scope.clone())),
                                )
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}-continue")))
                            .small()
                            .map(|b| if asks { b.primary() } else { b })
                            .label(
                                if s.status == huntaway_protocol::contracts::SubjectStatus::Known {
                                    "Open"
                                } else {
                                    "Continue"
                                },
                            )
                            .on_click(move |_, _, cx| o2(None, cx)),
                    ),
            )
            .child(level_bar(&s.levels).mt(px(12.)))
            .child(
                div()
                    .mt(px(8.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(16.))
                    .gap_y(px(4.))
                    .text_px(12.)
                    .line_height(px(18.))
                    .text_color(theme::muted())
                    .child({
                        let t = levels_text(&s.levels);
                        div()
                            .child(t.clone())
                            .a11y(Node::new(Role::Text).text(t).attr("data-testid", "levels"))
                    })
                    .child(huntaway_a11y::text(last_sat(s, now)))
                    .child(if guide_at.is_some() {
                        div()
                            .id(SharedString::from(format!("{id}-guide")))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_color(theme::accent())
                            .hover(|s| s.underline())
                            .cursor_pointer()
                            .on_click(move |_, _, cx| o3(Some(""), cx))
                            .child(icon(Icon::BookOpen, 12., theme::accent()))
                            .child("Guide")
                            .a11y(huntaway_a11y::button("Guide"))
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_color(theme::faint())
                            .child(icon(Icon::BookOpen, 12., theme::faint()))
                            .child(huntaway_a11y::text("No guide yet"))
                            .into_any_element()
                    })
                    .children(docs.map(|slug| {
                        let r = docs_route(&profile_id, &slug);
                        div()
                            .id(SharedString::from(format!("{id}-docs")))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_color(theme::faint())
                            .hover(|s| s.text_color(theme::accent()).underline())
                            .cursor_pointer()
                            .on_click(move |_, _, cx| app.update(cx, |a, cx| a.go(&r, cx)))
                            .child(icon(Icon::FileText, 12., theme::faint()))
                            .child("Docs")
                            .a11y(
                                huntaway_a11y::button("Docs")
                                    .title("The Docs document it refers to"),
                            )
                    })),
            )
            .a11y(Node::new(Role::ListItem).name(s.name.clone()))
            .into_any_element()
    }

    /// The subjects of every source in one list (`Subjects`).
    fn subjects(&mut self, with_project: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let mut read = 0;
        let mut failed: Vec<(String, String)> = Vec::new();
        let mut rows: Vec<(String, LearningSubject)> = Vec::new();
        for (s, q) in &self.queries {
            match &q.state.get().value {
                Some(Ok(v)) => {
                    read += 1;
                    let list: Vec<LearningSubject> =
                        serde_json::from_value(v.clone()).unwrap_or_default();
                    rows.extend(list.into_iter().map(|x| (s.host.clone(), x)));
                }
                Some(Err(e)) => failed.push((s.host.clone(), error_text(e))),
                None => {}
            }
        }
        let reading = read + failed.len() < self.queries.len();
        if !rows.is_empty() {
            let mut list = div().flex().flex_col().gap(px(10.));
            for (host, s) in &rows {
                list = list.child(self.row(host, s, with_project, cx));
            }
            out.push(
                list.a11y(Node::new(Role::List).name("Subjects"))
                    .into_any_element(),
            );
        } else if !reading && read > 0 {
            let this = cx.entity().downgrade();
            out.push(
                dashed([div()
                    .child(huntaway_a11y::text("No subjects yet. "))
                    .child(
                        div()
                            .id("new-subject-link")
                            .text_color(theme::accent())
                            .hover(|s| s.underline())
                            .cursor_pointer()
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |p, cx| p.open_new(window, cx));
                            })
                            .child("New subject")
                            .a11y(huntaway_a11y::button("New subject")),
                    )
                    .child(huntaway_a11y::text(if with_project {
                        " starts one: a part of one of your projects, or anything else, small enough to learn in a few sittings, such as “how a rocket engine’s turbopump works”."
                    } else {
                        " starts one: a part of the project to learn in a few sittings, such as “the language” or “how a chart runs”."
                    }))
                    .into_any_element()])
                .into_any_element(),
            );
        }
        if reading {
            out.push(huntaway_widgets::loading::spinner(13., theme::muted()));
        }
        let many = self.queries.len() > 1;
        let board = self.app.read(cx).board.clone();
        for (host, e) in failed {
            let name = board
                .hosts
                .iter()
                .find(|h| *h.id == host)
                .map_or(host.clone(), |h| h.name.clone());
            out.push(
                huntaway_widgets::modal::error_box(if many { format!("{name}: {e}") } else { e })
                    .into_any_element(),
            );
        }
        if !reading && let Some(f) = self.on_drawn.take() {
            f();
        }
        out
    }
}

impl Render for LearnPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = huntaway_widgets::narrow(window);
        let board = self.app.read(cx).board.clone();
        let on = learning_on(&board);
        let this = cx.entity().downgrade();
        let new_button = |cx: &mut Context<Self>| {
            let _ = cx;
            let this = this.clone();
            Button::new("new-subject")
                .small()
                .primary()
                .icon(Icon::Plus, 13.)
                .label("New subject")
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |p, cx| p.open_new(window, cx));
                })
                .into_any_element()
        };
        let (crumb_el, action, body): (AnyElement, Option<AnyElement>, Vec<AnyElement>) = match self
            .of
            .clone()
        {
            Of::Project(id) => {
                let project = board.projects.iter().find(|p| p.id == id).cloned();
                let learns = project
                    .as_ref()
                    .is_some_and(|p| host_learns(&board, &p.host_id));
                let crumb_el = crumb(
                    "learn-crumb",
                    project
                        .as_ref()
                        .map_or("Project".to_string(), |p| p.name.clone()),
                    &self.app,
                    Route::Board {
                        project_id: id.clone(),
                    },
                );
                let action = (on && learns && project.is_some()).then(|| new_button(cx));
                let body = if !on {
                    vec![experiment_off(&self.app)]
                } else if let Some(p) = &project {
                    if !learns {
                        let host = board
                            .hosts
                            .iter()
                            .find(|h| *h.id == *p.host_id)
                            .map_or("another host".to_string(), |h| h.name.clone());
                        vec![
                            dashed([div()
                                .child(huntaway_a11y::text(format!(
                                    "{} is on {host}, which hasn't Learning. {WHY_WITHOUT}",
                                    p.name
                                )))
                                .into_any_element()])
                            .into_any_element(),
                        ]
                    } else {
                        self.subjects(false, cx)
                    }
                } else {
                    vec![
                        div()
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text("Loading the project…"))
                            .into_any_element(),
                    ]
                };
                (crumb_el, action, body)
            }
            Of::Profile(name) => {
                let everywhere: Vec<_> = board.profiles.iter().filter(|p| p.name == name).collect();
                let own = everywhere
                    .iter()
                    .filter(|p| host_learns(&board, &p.host_id))
                    .count();
                let without: Vec<String> = everywhere
                    .iter()
                    .filter(|p| !host_learns(&board, &p.host_id))
                    .map(|p| {
                        board
                            .hosts
                            .iter()
                            .find(|h| *h.id == *p.host_id)
                            .map_or(p.host_id.to_string(), |h| h.name.clone())
                    })
                    .collect();
                let crumb_el = crumb(
                    "learn-crumb",
                    name.clone(),
                    &self.app,
                    Route::Profile {
                        profile: name.clone(),
                    },
                );
                let action = (on && own > 0).then(|| new_button(cx));
                let mut body = vec![];
                if !on {
                    body.push(experiment_off(&self.app));
                } else {
                    if own > 0 {
                        body.extend(self.subjects(true, cx));
                    }
                    if !without.is_empty() {
                        let names = match without.len() {
                            1 => without[0].clone(),
                            2 => format!("{} and {}", without[0], without[1]),
                            n => format!("{}, and {}", without[..n - 1].join(", "), without[n - 1]),
                        };
                        body.push(
                                div()
                                    .px(px(8.))
                                    .text_center()
                                    .text_px(12.)
                                    .line_height(px(18.))
                                    .text_color(theme::faint())
                                    .child({
                                        let t = format!(
                                            "Not shown: {name}'s subjects on {names}, which {} Learning. {WHY_WITHOUT}",
                                            if without.len() == 1 { "hasn't" } else { "haven't" }
                                        );
                                        div().child(t.clone()).a11y(
                                            Node::new(Role::Paragraph).text(t).attr("data-testid", "hosts-without"),
                                        )
                                    })
                                    .into_any_element(),
                            );
                    }
                }
                (crumb_el, action, body)
            }
        };
        if !on && let Some(f) = self.on_drawn.take() {
            f();
        }
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(header(&self.app, narrow, crumb_el, learn_title(), action))
            .child(
                crate::task::section::scroll_column(
                    "learn-page",
                    window,
                    cx,
                    div()
                        .w_full()
                        .max_w(px(768.))
                        .mx_auto()
                        .p(px(if narrow { 12. } else { 24. }))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .children(body),
                )
                .flex_1()
                .min_h_0(),
            )
            .children(self.adding.clone())
    }
}

/// A host's name for an id.
pub(crate) fn host_name(board: &Board, host: &str) -> String {
    board
        .hosts
        .iter()
        .find(|h| *h.id == *host)
        .map_or(host.to_owned(), |h| h.name.clone())
}

/// Calls a learning method as a change on `host` and answers its value or why it failed.
pub(crate) fn mutate(
    client: &Client,
    host: &str,
    method: &'static str,
    payload: Value,
) -> LocalBoxFuture<'static, Result<Value, String>> {
    let (client, host) = (client.clone(), host.to_owned());
    Box::pin(async move {
        client
            .mutate(&host, method, payload)
            .await
            .map_err(|e| error_text(&e))
    })
}

/// Calls a learning method on `host` without reading the learning queries again (the editors' saves: `callRpc`).
pub(crate) fn call(
    client: &Client,
    host: &str,
    method: &'static str,
    payload: Value,
) -> LocalBoxFuture<'static, Result<Value, String>> {
    let fut = client.call(host, method, payload);
    Box::pin(async move { fut.await.map_err(|e| error_text(&e)) })
}
