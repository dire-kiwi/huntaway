//! A subject's page (apps/web's `components/learning/SubjectPage.tsx`): its thread's [`TaskView`] with the subject
//! beside it ([`SubjectAside`]: its levels, its objectives and their questions, Remove) and its guide as a tab of its own
//! ([`GuideView`], while the route is `…/learn/<subject>/guide/<page>`). A subject whose thread was deleted shows what was
//! asked and answered, or its guide alone.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Task, Window, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::Client;
use huntaway_client::query::{Query, QueryOptions};
use huntaway_client::route::Route;
use huntaway_markdown::{Markdown, Options};
use huntaway_protocol::contracts::{
    LearningObjective, LearningSubjectDetail, Mark, QuizQuestion, SubjectStatus,
};
use huntaway_widgets::help::Help;
use huntaway_widgets::modal::{ConfirmModal, error_box};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::tooltip::Titled as _;
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::guide::GuideView;
use super::text::{
    docs_route, kind_label, level_said, levels_text, needs_text, status_said, subject_route,
};
use super::{crumb, host_learns, last_sat, learning_on, level_bar, pill};
use crate::app::{AppState, error_text};
use crate::task::{ExtraTab, Mode, TaskView};

/// Markdown views kept by a key, made once and given their text as it changes.
#[derive(Default)]
pub(crate) struct Mds(HashMap<String, Entity<Markdown>>);

impl Mds {
    pub fn get(&mut self, key: &str, text: &str, code: bool, cx: &mut App) -> Entity<Markdown> {
        if let Some(md) = self.0.get(key) {
            if md.read(cx).source() != text {
                let t = SharedString::from(text.to_owned());
                md.update(cx, |m, cx| m.set_source(t, cx));
            }
            return md.clone();
        }
        let options = Options {
            highlight_code: code,
            ..crate::markdown::page_options(cx)
        };
        let t = SharedString::from(text.to_owned());
        let md = cx.new(|cx| crate::markdown::view(t, options, cx));
        self.0.insert(key.to_owned(), md.clone());
        md
    }
}

/// `/p/<project>/learn/<subject>` or `/profile/<name>/learn/<subject>`, and `…/guide/<page>`.
pub struct SubjectPage {
    app: Entity<AppState>,
    client: Client,
    project: Option<String>,
    profile: Option<String>,
    pub subject: String,
    guide: Option<String>,
    /// The page of the guide last read, to come back to from the thread.
    last_page: String,
    host: Option<String>,
    query: Option<Query>,
    view: Option<(String, Entity<TaskView>)>,
    aside: Option<Entity<SubjectAside>>,
    guide_view: Option<Entity<GuideView>>,
    on_drawn: Option<Box<dyn FnOnce()>>,
    _follow: Option<Task<()>>,
    _observe: gpui::Subscription,
}

impl SubjectPage {
    pub fn new(
        app: Entity<AppState>,
        client: Client,
        route: &Route,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&app, |this, _, cx| {
            this.read(cx);
            cx.notify();
        });
        let mut page = Self {
            app,
            client,
            project: None,
            profile: None,
            subject: String::new(),
            guide: None,
            last_page: String::new(),
            host: None,
            query: None,
            view: None,
            aside: None,
            guide_view: None,
            on_drawn: None,
            _follow: None,
            _observe: observe,
        };
        page.set_route(route, cx);
        page
    }

    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    /// Follows the route: another subject is read anew; another page of the guide is shown.
    pub fn set_route(&mut self, route: &Route, cx: &mut Context<Self>) {
        let (project, profile, subject, guide) = match route {
            Route::Learn {
                project_id,
                subject: Some(s),
                guide,
            } => (Some(project_id.clone()), None, s.clone(), guide.clone()),
            Route::ProfileLearn {
                profile,
                subject: Some(s),
                guide,
            } => (None, Some(profile.clone()), s.clone(), guide.clone()),
            _ => return,
        };
        if subject != self.subject || project != self.project || profile != self.profile {
            self.subject = subject;
            self.project = project;
            self.profile = profile;
            self.host = None;
            self.query = None;
            self.view = None;
            self.aside = None;
            self.guide_view = None;
            self.last_page = String::new();
        }
        if let Some(g) = &guide {
            self.last_page = g.clone();
        }
        self.guide = guide;
        if let Some(g) = &self.guide_view {
            let page = self.guide.clone();
            g.update(cx, |g, cx| g.set_page(page, cx));
        }
        self.read(cx);
        cx.notify();
    }

    /// The subject's host: its project's; for one of no project its thread's, else the first host its profile is on
    /// that has Learning.
    fn host_now(&self, cx: &App) -> Option<String> {
        let board = &self.app.read(cx).board;
        match (&self.project, &self.profile) {
            (Some(p), _) => board
                .projects
                .iter()
                .find(|x| &x.id == p)
                .map(|x| x.host_id.to_string()),
            (_, Some(name)) => board
                .tasks
                .values()
                .find(|t| {
                    t.learning_subject_id.clone().flatten().as_deref()
                        == Some(self.subject.as_str())
                })
                .map(|t| t.host_id.to_string())
                .or_else(|| {
                    board
                        .profiles
                        .iter()
                        .find(|p| &p.name == name && host_learns(board, &p.host_id))
                        .map(|p| p.host_id.to_string())
                }),
            _ => None,
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let host = self.host_now(cx);
        if host.is_none() || host == self.host {
            return;
        }
        self.host = host.clone();
        let host = host.unwrap_or_default();
        let q = self.client.query(
            &host,
            "learning.subject",
            json!({ "id": self.subject }),
            QueryOptions::default(),
        );
        let state = q.state.clone();
        self._follow = Some(cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = state.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
        self.query = Some(q);
    }

    fn here(&self, page: Option<&str>) -> Route {
        subject_route(
            self.project.as_deref(),
            self.profile.as_deref(),
            &self.subject,
            page,
        )
    }

    fn guide_view(
        &mut self,
        host: &str,
        detail: &LearningSubjectDetail,
        cx: &mut Context<Self>,
    ) -> Entity<GuideView> {
        if let Some(g) = &self.guide_view {
            let s = detail.subject.clone();
            g.update(cx, |g, cx| g.set_subject(s, cx));
            return g.clone();
        }
        let app = self.app.clone();
        let route_of = {
            let (pr, pf, s) = (
                self.project.clone(),
                self.profile.clone(),
                self.subject.clone(),
            );
            move |page: &str| subject_route(pr.as_deref(), pf.as_deref(), &s, Some(page))
        };
        let on_page: super::OnPage = Rc::new(move |page: &str, cx: &mut App| {
            let r = route_of(page);
            app.update(cx, |a, cx| a.go(&r, cx));
        });
        let (client, app, host, subject, page) = (
            self.client.clone(),
            self.app.clone(),
            host.to_owned(),
            detail.subject.clone(),
            self.guide.clone(),
        );
        let g = cx.new(|cx| GuideView::new(app, client, host, subject, page, on_page, cx));
        self.guide_view = Some(g.clone());
        g
    }
}

impl Render for SubjectPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = huntaway_widgets::narrow(window);
        let board = self.app.read(cx).board.clone();
        let on = learning_on(&board);
        let state = self.query.as_ref().map(|q| q.state.get());
        let detail: Option<LearningSubjectDetail> = state
            .as_ref()
            .and_then(|s| s.value.as_ref())
            .and_then(|v| v.as_ref().ok())
            .and_then(|v| serde_json::from_value(v.clone()).ok());
        let failed = state
            .as_ref()
            .and_then(|s| s.value.as_ref())
            .and_then(|v| v.as_ref().err())
            .cloned();
        let gone = failed
            .as_ref()
            .is_some_and(|e| matches!(e, huntaway_client::CallError::Failed(v) if v.get("_tag").and_then(|t| t.as_str()) == Some("NotFound")));
        let host = self.host.clone();
        if let (true, Some(host), Some(detail), false) = (on, &host, &detail, gone) {
            // The aside, kept and given the detail as it comes.
            let aside = match &self.aside {
                Some(a) => {
                    let d = detail.clone();
                    a.update(cx, |a, cx| a.set_detail(d, cx));
                    a.clone()
                }
                None => {
                    let (app, client, host, d) = (
                        self.app.clone(),
                        self.client.clone(),
                        host.clone(),
                        detail.clone(),
                    );
                    let a = cx.new(|_| SubjectAside::new(app, client, host, d));
                    self.aside = Some(a.clone());
                    a
                }
            };
            if let Some(task_id) = detail.subject.task_id.clone() {
                let guide = self.guide_view(host, detail, cx);
                let view = match &self.view {
                    Some((k, v)) if *k == task_id => v.clone(),
                    _ => {
                        let app = self.app.read(cx);
                        let (router, store) = (app.router.clone(), app.store.clone());
                        let client = self.client.clone();
                        let id = task_id.clone();
                        let v = cx.new(|cx| {
                            TaskView::new(
                                client,
                                Some(router),
                                Some(store),
                                id,
                                Mode::Page,
                                window,
                                cx,
                            )
                        });
                        self.view = Some((task_id.clone(), v.clone()));
                        v
                    }
                };
                let shown = self.guide.is_some();
                let pick = {
                    let app = self.app.clone();
                    let last = self.last_page.clone();
                    let here_guide = self.here(Some(&last));
                    let here_thread = self.here(None);
                    Rc::new(move |own: bool, cx: &mut App| {
                        let r = if own {
                            here_guide.clone()
                        } else {
                            here_thread.clone()
                        };
                        app.update(cx, |a, cx| a.go(&r, cx));
                    })
                };
                view.update(cx, |v, cx| {
                    v.set_aside(Some(aside.into()), cx);
                    v.set_extra(
                        Some(ExtraTab {
                            id: "guide".into(),
                            content: guide.into(),
                            shown,
                            on_pick: pick,
                        }),
                        cx,
                    );
                });
                if let Some(f) = self.on_drawn.take() {
                    window.on_next_frame(move |_, _| f());
                }
                return view.into_any_element();
            }
        }
        // No thread (or not yet read): the page of its own.
        let back = match (&self.project, &self.profile) {
            (Some(p), _) => Route::Learn {
                project_id: p.clone(),
                subject: None,
                guide: None,
            },
            (_, p) => Route::ProfileLearn {
                profile: p.clone().unwrap_or_default(),
                subject: None,
                guide: None,
            },
        };
        let project_name = self
            .project
            .as_ref()
            .and_then(|p| board.projects.iter().find(|x| &x.id == p))
            .map(|p| p.name.clone())
            .or(self.profile.clone())
            .unwrap_or_else(|| "Project".into());
        let title = div()
            .min_w_0()
            .truncate()
            .text_px(14.)
            .line_height(px(21.))
            .semibold()
            .child(
                detail
                    .as_ref()
                    .map_or("Subject".to_string(), |d| d.subject.name.clone()),
            )
            .into_any_element();
        let asked = (on && detail.is_some() && !gone && self.guide.is_some()).then(|| {
            let (app, r) = (self.app.clone(), self.here(None));
            div()
                .id("what-was-asked")
                .text_px(12.5)
                .text_color(theme::accent())
                .hover(|s| s.underline())
                .cursor_pointer()
                .on_click(move |_, _, cx| app.update(cx, |a, cx| a.go(&r, cx)))
                .child(huntaway_a11y::text("What was asked"))
                .into_any_element()
        });
        let head = super::header(
            &self.app,
            narrow,
            crumb(
                "subject-crumb",
                format!("{project_name} · Learn"),
                &self.app,
                back.clone(),
            ),
            title,
            asked,
        );
        let body: AnyElement = if let (true, Some(host), Some(detail), false, true) =
            (on, &host, &detail, gone, self.guide.is_some())
        {
            let g = self.guide_view(host, detail, cx);
            div().flex_1().min_h_0().child(g).into_any_element()
        } else {
            let inner: AnyElement = if !on {
                div()
                    .child(huntaway_a11y::text(
                        "Learning is an experiment: switch it on in Settings → Experiments.",
                    ))
                    .into_any_element()
            } else if gone {
                let app = self.app.clone();
                div()
                    .flex()
                    .flex_wrap()
                    .child(huntaway_a11y::text(
                        "This subject isn't there any more.\u{a0}",
                    ))
                    .child(
                        div()
                            .id("back-to-learn")
                            .text_color(theme::accent())
                            .hover(|s| s.underline())
                            .cursor_pointer()
                            .on_click(move |_, _, cx| app.update(cx, |a, cx| a.go(&back, cx)))
                            .child(huntaway_a11y::text("Back to the Learn page")),
                    )
                    .into_any_element()
            } else if let Some(e) = &failed {
                error_box(error_text(e)).into_any_element()
            } else if let (Some(_), Some(aside)) = (&detail, &self.aside) {
                div()
                    .child(div().mb(px(16.)).child(huntaway_a11y::text(
                        "Its thread was deleted: what was asked and answered is kept here.",
                    )))
                    .child(aside.clone())
                    .into_any_element()
            } else {
                div()
                    .child(huntaway_a11y::text("Loading the subject…"))
                    .into_any_element()
            };
            if (detail.is_some() || failed.is_some() || !on)
                && let Some(f) = self.on_drawn.take()
            {
                window.on_next_frame(move |_, _| f());
            }
            crate::task::section::scroll_column(
                "subject-page",
                window,
                cx,
                div()
                    .w_full()
                    .max_w(px(576.))
                    .mx_auto()
                    .p(px(if narrow { 12. } else { 24. }))
                    .text_px(13.)
                    .line_height(px(19.5))
                    .text_color(theme::muted())
                    .child(inner),
            )
            .flex_1()
            .min_h_0()
            .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(head)
            .child(body)
            .into_any_element()
    }
}

/// The column beside the thread (`SubjectAside`): the subject, its objectives and their questions, and Remove.
pub struct SubjectAside {
    app: Entity<AppState>,
    client: Client,
    host: String,
    detail: LearningSubjectDetail,
    open: HashSet<String>,
    scope_open: bool,
    retired_open: bool,
    mds: Mds,
    confirm: Option<Entity<ConfirmModal>>,
    model_error: Option<String>,
}

impl SubjectAside {
    fn new(
        app: Entity<AppState>,
        client: Client,
        host: String,
        detail: LearningSubjectDetail,
    ) -> Self {
        Self {
            app,
            client,
            host,
            detail,
            open: HashSet::new(),
            scope_open: false,
            retired_open: false,
            mds: Mds::default(),
            confirm: None,
            model_error: None,
        }
    }

    fn set_detail(&mut self, d: LearningSubjectDetail, cx: &mut Context<Self>) {
        if self.detail != d {
            self.detail = d;
            cx.notify();
        }
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.detail.subject.clone();
        let mut body: Vec<SharedString> = vec!["Its thread, its objectives and every question asked on it are deleted. The other subjects are left as they are.".into()];
        if s.guide_at.clone().flatten().is_some() {
            body.push("Its guide, and what you asked on it, go with it.".into());
        }
        let (client, host, app) = (self.client.clone(), self.host.clone(), self.app.clone());
        let profile_name = crate::model::profile_of(&app.read(cx).board, &host, &s.profile_id);
        let this = cx.entity().downgrade();
        let modal = cx.new(|_| {
            ConfirmModal::new(
                format!("Remove {}?", s.name),
                body,
                "Remove",
                move |_, cx| {
                    let run =
                        super::mutate(&client, &host, "learning.remove", json!({ "id": s.id }));
                    let (app, project, profile) =
                        (app.clone(), s.project_id.clone(), profile_name.clone());
                    cx.spawn(async move |cx| {
                        run.await?;
                        let route = match (project, profile) {
                            (Some(p), _) => Route::Learn {
                                project_id: p,
                                subject: None,
                                guide: None,
                            },
                            (None, Some(p)) => Route::ProfileLearn {
                                profile: p,
                                subject: None,
                                guide: None,
                            },
                            _ => Route::Home,
                        };
                        cx.update(|cx| app.update(cx, |a, cx| a.go(&route, cx)));
                        Ok(())
                    })
                },
                move |_, cx| {
                    let _ = this.update(cx, |a, cx| {
                        a.confirm = None;
                        cx.notify();
                    });
                },
            )
            .danger()
        });
        let _ = window;
        self.confirm = Some(modal);
        cx.notify();
    }

    /// The model the guide and questions are built on (`BuildModel`), for a thread on Claude Code.
    fn build_model(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = &self.detail.subject;
        let board = &self.app.read(cx).board;
        let thread = s.task_id.as_ref().and_then(|t| board.tasks.get(t))?;
        let project = s
            .project_id
            .as_ref()
            .and_then(|p| board.projects.iter().find(|x| &x.id == p));
        let configs = crate::task::model::available_configs(
            board,
            &self.host,
            &s.profile_id,
            project.map(|p| &*p.item),
        );
        let config = configs
            .iter()
            .find(|c| Some(&c.id) == thread.claude_config_id.as_ref())
            .or(configs.first());
        let claude = config.is_none_or(|c| {
            serde_json::to_value(c.agent)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .is_none_or(|a| a == "claude")
        });
        if !claude {
            return None;
        }
        let value = s.build_model.clone().flatten().unwrap_or_default();
        let mut options = vec![SelectOption::new("", "Same as the thread")];
        for m in ["fable", "opus", "sonnet", "haiku"] {
            let mut c = m.chars();
            let label: String = c
                .next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default();
            options.push(SelectOption::new(m, label));
        }
        let (client, host, id) = (self.client.clone(), self.host.clone(), s.id.clone());
        let this = cx.entity().downgrade();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_px(12.)
                        .line_height(px(18.))
                        .text_color(theme::muted())
                        .child(div().flex_none().child(huntaway_a11y::text("Guide and questions")))
                        .child(
                            Select::new("build-model", value, options)
                                .title("Model for the guide and questions")
                                .h(px(24.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(theme::line())
                                .px(px(4.))
                                .text_color(theme::muted())
                                .min_w_0()
                                .flex_1()
                                .text_px(11.5)
                                .on_change(move |v, _, cx| {
                                    let m = if v.is_empty() { json!(null) } else { json!(v.to_string()) };
                                    let run = super::mutate(&client, &host, "learning.update", json!({ "id": id, "patch": { "build_model": m } }));
                                    let this = this.clone();
                                    cx.spawn(async move |cx| {
                                        let r = run.await;
                                        let _ = this.update(cx, |a, cx| {
                                            a.model_error = r.err();
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                }),
                        )
                        .child(Help::new("build-model-help", "Guide and questions").child(
                            huntaway_a11y::text("The model that reads the code, writes the guide and prepares each question with its answer. The thread hands it that work as a subagent (learning-builder) and waits for it. “Same as the thread” has the thread do it all itself. Claude Code threads only. A change applies from the thread's next turn."),
                        )),
                )
                .children(self.model_error.clone().map(|e| {
                    div()
                        .text_px(11.5)
                        .text_color(tw::red_400())
                        .child(huntaway_a11y::text(format!("Couldn't change the model: {e}")))
                }))
                .into_any_element(),
        )
    }

    fn objective(&mut self, o: &LearningObjective, cx: &mut Context<Self>) -> AnyElement {
        let open = self.open.contains(&o.id);
        let (word, bg, fg, _) = level_said(o.level.as_str());
        let asked: Vec<QuizQuestion> = self
            .detail
            .questions
            .iter()
            .filter(|q| q.objectives.contains(&o.id) && !q.r#final)
            .cloned()
            .collect();
        let id = o.id.clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(8.))
            .pb(px(8.))
            .pl(px(28.))
            .text_px(12.)
            .line_height(px(18.));
        if open {
            if let Some(n) = &o.needs {
                body = body.child(
                    div()
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(format!("Needs {}.", needs_text(n)))),
                );
            }
            if !o.refs.is_empty() {
                body = body.child(div().flex().flex_wrap().gap(px(4.)).children(
                    o.refs.iter().map(|r| {
                        let link = r.starts_with("http://") || r.starts_with("https://");
                        div()
                            .rounded(px(4.))
                            .bg(white(0.05))
                            .px(px(4.))
                            .py(px(2.))
                            .font_family(theme::MONO)
                            .text_px(11.)
                            .text_color(if link {
                                theme::accent()
                            } else {
                                theme::muted()
                            })
                            .child(huntaway_a11y::text(r.clone()))
                    }),
                ));
            }
            if asked.is_empty() {
                body = body.child(
                    div()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("Not asked yet.")),
                );
            } else {
                for q in &asked {
                    let counts = o.counting.contains(&q.id);
                    body = body.child(self.question(q, counts, cx));
                }
            }
        }
        div()
            .rounded(px(6.))
            .border_1()
            .border_color(if open {
                theme::line().into()
            } else {
                gpui::transparent_black()
            })
            .hover(|s| s.border_color(theme::line()))
            .child(
                div()
                    .id(SharedString::from(format!("objective-{id}")))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .px(px(8.))
                    .py(px(6.))
                    .text_px(12.5)
                    .line_height(px(18.75))
                    .hover(|s| s.bg(white(0.03)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |a, _, _, cx| {
                        if !a.open.remove(&id) {
                            a.open.insert(id.clone());
                        }
                        cx.notify();
                    }))
                    .child(div().mt(px(4.)).flex_none().map(|d| {
                        let i = icon(Icon::ChevronRight, 12., theme::faint());
                        d.child(if open {
                            i.with_transformation(gpui::Transformation::rotate(gpui::percentage(
                                0.25,
                            )))
                        } else {
                            i
                        })
                    }))
                    .child(
                        div()
                            .mt(px(1.))
                            .flex_none()
                            .font_family(theme::MONO)
                            .text_px(11.5)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(format!("O{}", o.number))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text(o.text.clone()))
                            .when(!o.core, |d| {
                                d.child(
                                    div()
                                        .ml(px(6.))
                                        .text_px(11.)
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text("(extra)")),
                                )
                            }),
                    )
                    .child(pill(word, bg, fg))
                    .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button).expanded(open)),
            )
            .when(open, |d| d.child(body))
            .into_any_element()
    }

    /// A question asked (`QuestionRow`).
    fn question(&mut self, q: &QuizQuestion, counts: bool, cx: &mut Context<Self>) -> AnyElement {
        let prompt = self.mds.get(&format!("q{}", q.id), &q.prompt, true, cx);
        let code = q.starter.is_some() || matches!(q.kind.as_str(), "write" | "fix");
        let now = self.app.read(cx).now();
        let mark = q.mark.map(|m| {
            let (t, bg, fg) = match m {
                Mark::Correct => (
                    if q.hinted {
                        "correct, with a hint"
                    } else {
                        "correct"
                    },
                    alpha(tw::emerald_500(), 0.1),
                    tw::emerald_300().into(),
                ),
                Mark::Partly => (
                    "partly",
                    alpha(tw::amber_500(), 0.1),
                    tw::amber_300().into(),
                ),
                Mark::Wrong => ("wrong", alpha(tw::red_500(), 0.1), tw::red_300().into()),
                Mark::Unanswered => ("not answered", white(0.06), theme::muted().into()),
            };
            pill(t, bg, fg).ml_auto()
        });
        let answer = q.answer.clone().map(|a| {
            let shown = if code && a != "I don't know" {
                div()
                    .rounded(px(6.))
                    .bg(huntaway_markdown::style::code_block_bg())
                    .p(px(8.))
                    .font_family(theme::MONO)
                    .text_px(11.5)
                    .child(huntaway_a11y::text(a))
            } else {
                div()
                    .rounded(px(4.))
                    .border_l_2()
                    .border_color(theme::line_strong())
                    .bg(white(0.03))
                    .px(px(8.))
                    .py(px(4.))
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(a))
            };
            div()
                .child(
                    div()
                        .mb(px(2.))
                        .text_px(11.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("Your answer")),
                )
                .child(shown)
        });
        let feedback = (q.mark.is_some() && q.mark != Some(Mark::Unanswered))
            .then(|| q.feedback.clone())
            .flatten()
            .map(|f| {
                let md = self.mds.get(&format!("f{}", q.id), &f, true, cx);
                div().text_px(12.5).child(md)
            });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(alpha(theme::panel(), 0.6))
            .p(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_px(11.5)
                    .line_height(px(17.25))
                    .text_color(theme::faint())
                    .child(
                        div()
                            .font_family(theme::MONO)
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(format!("Q{}", q.number))),
                    )
                    .child(huntaway_a11y::text(format!("· {}", kind_label(q.kind))))
                    .when(q.hinted, |d| d.child(huntaway_a11y::text("· hinted")))
                    .when(counts, |d| {
                        d.child(
                            div()
                                .id("counts")
                                .child(huntaway_a11y::text("· counts"))
                                .titled(
                                    huntaway_a11y::Node::new(huntaway_a11y::Role::Generic),
                                    "It counts towards the objective's level",
                                ),
                        )
                    })
                    .map(|d| match mark {
                        Some(m) => d.child(m),
                        None => d.child(div().ml_auto().child(huntaway_a11y::text(
                            if q.answer.is_none() {
                                "waiting for your answer"
                            } else {
                                "waiting for the mark"
                            },
                        ))),
                    }),
            )
            .child(div().text_px(12.5).child(prompt))
            .children(answer)
            .children(feedback)
            .child(div().text_px(11.).text_color(theme::faint()).child(
                crate::model::parse_time(&q.asked_at).map_or(String::new(), |t| {
                    format!("Asked {}", huntaway_widgets::time::time_ago(t, now))
                }),
            ))
            .a11y(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                    .name(format!("Q{}", q.number)),
            )
            .into_any_element()
    }
}

fn section_title(t: &'static str) -> gpui::Div {
    div()
        .text_px(11.)
        .line_height(px(16.5))
        .semibold()
        .text_color(theme::faint())
        .child(t.to_uppercase())
}

impl Render for SubjectAside {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.detail.subject.clone();
        let (status, sbg, sfg) = status_said(s.status);
        let now = self.app.read(cx).now();
        let profile_name =
            crate::model::profile_of(&self.app.read(cx).board, &self.host, &s.profile_id);
        let current: Vec<LearningObjective> = self
            .detail
            .objectives
            .iter()
            .filter(|o| !o.retired)
            .cloned()
            .collect();
        let retired: Vec<LearningObjective> = self
            .detail
            .objectives
            .iter()
            .filter(|o| o.retired)
            .cloned()
            .collect();
        let finals: Vec<QuizQuestion> = self
            .detail
            .questions
            .iter()
            .filter(|q| q.r#final)
            .cloned()
            .collect();
        let guide_link = s.guide_at.clone().flatten().map(|_| {
            let r = subject_route(
                s.project_id.as_deref(),
                profile_name.as_deref(),
                &s.id,
                Some(""),
            );
            let app = self.app.clone();
            div()
                .id("aside-guide")
                .flex()
                .items_center()
                .gap(px(4.))
                .text_color(theme::accent())
                .hover(|s| s.underline())
                .cursor_pointer()
                .on_click(move |_, _, cx| app.update(cx, |a, cx| a.go(&r, cx)))
                .child(icon(Icon::BookOpen, 12., theme::accent()))
                .child(huntaway_a11y::text("Guide"))
        });
        let docs_link = s.guide.clone().map(|slug| {
            let r = docs_route(&s.profile_id, &slug);
            let app = self.app.clone();
            div()
                .id("aside-docs")
                .flex()
                .items_center()
                .gap(px(4.))
                .text_color(theme::faint())
                .hover(|s| s.text_color(theme::accent()).underline())
                .cursor_pointer()
                .on_click(move |_, _, cx| app.update(cx, |a, cx| a.go(&r, cx)))
                .child(icon(Icon::BookOpen, 12., theme::faint()))
                .child(huntaway_a11y::text("Docs"))
                .titled(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Button),
                    "The Docs document it refers to",
                )
        });
        let summary = s.summary.clone().map(|t| {
            let md = self.mds.get("summary", &t, false, cx);
            div()
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line())
                .bg(white(0.02))
                .px(px(12.))
                .py(px(8.))
                .text_px(12.5)
                .child(
                    div()
                        .mb(px(4.))
                        .text_px(11.5)
                        .text_color(theme::faint())
                        .child(if s.status == SubjectStatus::Known {
                            "How you finished"
                        } else {
                            "Where you stopped"
                        }),
                )
                .child(md)
        });
        let model = self.build_model(cx);
        let mut objectives = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(section_title("Objectives"));
        if current.is_empty() {
            objectives = objectives.child(
                div()
                    .text_px(12.5)
                    .line_height(px(18.75))
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(
                        "None yet: the agent proposes them at the first sitting.",
                    )),
            );
        } else {
            for o in &current {
                objectives = objectives.child(self.objective(o, cx));
            }
        }
        let finals_el = (!finals.is_empty()).then(|| {
            let mut d = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(section_title("Final task"));
            for q in &finals {
                d = d.child(self.question(q, false, cx));
            }
            d
        });
        let retired_el = (!retired.is_empty()).then(|| {
            let open = self.retired_open;
            let mut d = div().child(
                div()
                    .id("retired")
                    .cursor_pointer()
                    .text_px(11.)
                    .semibold()
                    .text_color(theme::faint())
                    .on_click(cx.listener(|a, _, _, cx| {
                        a.retired_open = !a.retired_open;
                        cx.notify();
                    }))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(disclosure(open, theme::faint().into()))
                    .child(huntaway_a11y::text(format!("RETIRED ({})", retired.len()))),
            );
            if open {
                let mut list = div().mt(px(8.)).flex().flex_col().gap(px(4.)).opacity(0.7);
                for o in &retired {
                    list = list.child(self.objective(o, cx));
                }
                d = d.child(list);
            }
            d
        });
        let scope_open = self.scope_open;
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("subject-name")
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_px(14.)
                                    .line_height(px(21.))
                                    .semibold()
                                    .text_color(theme::fg())
                                    .child(huntaway_a11y::text(s.name.clone()))
                                    .titled(
                                        huntaway_a11y::Node::new(huntaway_a11y::Role::Generic),
                                        s.name.clone(),
                                    ),
                            )
                            .child(pill(status, sbg, sfg)),
                    )
                    .child(level_bar(&s.levels))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x(px(12.))
                            .gap_y(px(4.))
                            .text_px(12.)
                            .line_height(px(18.))
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(levels_text(&s.levels)))
                            .child(huntaway_a11y::text(last_sat(&s, now)))
                            .children(guide_link)
                            .children(docs_link),
                    )
                    .children(model)
                    .when(!s.scope.is_empty(), |d| {
                        d.child(
                            div()
                                .text_px(12.5)
                                .line_height(px(18.75))
                                .child(
                                    div()
                                        .id("what-it-covers")
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .cursor_pointer()
                                        .text_color(theme::faint())
                                        .hover(|s| s.text_color(theme::muted()))
                                        .on_click(cx.listener(|a, _, _, cx| {
                                            a.scope_open = !a.scope_open;
                                            cx.notify();
                                        }))
                                        .child(disclosure(scope_open, theme::faint().into()))
                                        .child(huntaway_a11y::text("What it covers")),
                                )
                                .when(scope_open, |d| {
                                    d.child(
                                        div()
                                            .mt(px(4.))
                                            .text_color(theme::muted())
                                            .child(huntaway_a11y::text(s.scope.clone())),
                                    )
                                }),
                        )
                    })
                    .children(summary),
            )
            .child(objectives)
            .children(finals_el)
            .children(retired_el)
            .child(
                div()
                    .border_t_1()
                    .border_color(theme::line())
                    .pt(px(12.))
                    .child(
                        // A ghost button in red (`text-red-300 hover:text-red-200`).
                        div()
                            .id("remove-subject")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(28.))
                            .px(px(10.))
                            .rounded(px(6.))
                            .text_px(12.5)
                            .text_color(tw::red_300())
                            .hover(|s| s.bg(white(0.05)).text_color(tw::red_200()))
                            .cursor_pointer()
                            .on_click(cx.listener(|a, _, window, cx| a.remove(window, cx)))
                            .child(icon(Icon::Trash2, 12., tw::red_300()))
                            .child(huntaway_a11y::text("Remove subject")),
                    ),
            )
            .children(self.confirm.clone())
            .a11y(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                    .attr("data-testid", "subject-aside"),
            )
    }
}

/// A `<details>` summary's marker: a small filled triangle, pointing down when open.
pub(crate) fn disclosure(open: bool, color: gpui::Hsla) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let o = b.origin;
            let mut p = gpui::PathBuilder::fill();
            if open {
                p.move_to(o + gpui::point(px(0.), px(2.)));
                p.line_to(o + gpui::point(px(8.), px(2.)));
                p.line_to(o + gpui::point(px(4.), px(8.)));
            } else {
                p.move_to(o + gpui::point(px(1.), px(1.)));
                p.line_to(o + gpui::point(px(7.), px(5.)));
                p.line_to(o + gpui::point(px(1.), px(9.)));
            }
            p.close();
            if let Ok(path) = p.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(8.))
    .h(px(10.))
    .flex_none()
}
