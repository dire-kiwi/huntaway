//! New subject (apps/web's `components/learning/NewSubject.tsx`): where it is (a project, or from a profile's page none),
//! its name, what it should cover, and a Docs document to work from. `learning.create` makes the subject and its thread
//! and starts it; the subject's page opens on it. Its two models (HE-134) are Claude's aliases or the default; not done:
//! a Codex or ACP config's own models, and "Specific model…".

use std::rc::Rc;

use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    Task, Window, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::Client;
use huntaway_client::board::HostItem;
use huntaway_editor::{InputEvent, InputStyle, TextArea, TextInput};
use huntaway_protocol::domain::{Profile, Project};
use huntaway_widgets::controls::{Button, Field};
use huntaway_widgets::help::Help;
use huntaway_widgets::modal::{Modal, error_box, modal_footer};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha};
use serde_json::json;

use super::text::{guide_slug, subject_route};
use crate::app::AppState;

/// Where a new subject can be.
#[derive(Clone)]
struct Place {
    key: String,
    label: String,
    host: String,
    project: Option<HostItem<Project>>,
    profile: Option<HostItem<Profile>>,
}

pub struct NewSubject {
    app: Entity<AppState>,
    client: Client,
    places: Vec<Place>,
    place: String,
    name: Entity<TextInput>,
    scope: Entity<TextInput>,
    docs: Entity<TextInput>,
    existing: bool,
    /// The thread's model and the one its guide and questions are built on: "" for the default.
    model: String,
    build_model: String,
    busy: bool,
    error: Option<String>,
    on_close: Rc<dyn Fn(&mut App)>,
    _task: Option<Task<()>>,
}

impl NewSubject {
    pub fn new(
        app: Entity<AppState>,
        client: Client,
        projects: Vec<HostItem<Project>>,
        profiles: Vec<HostItem<Profile>>,
        on_close: Rc<dyn Fn(&mut App)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = app.read(cx).board.clone();
        let many = profiles.len() > 1;
        let mut places: Vec<Place> = profiles
            .iter()
            .map(|p| Place {
                key: format!("none:{}:{}", p.host_id, p.id),
                label: if many {
                    format!("No project ({})", super::host_name(&board, &p.host_id))
                } else {
                    "No project".into()
                },
                host: p.host_id.to_string(),
                project: None,
                profile: Some(p.clone()),
            })
            .collect();
        places.extend(projects.iter().map(|p| Place {
            key: format!("{}:{}", p.host_id, p.id),
            label: p.name.clone(),
            host: p.host_id.to_string(),
            project: Some(p.clone()),
            profile: None,
        }));
        let place = places.first().map(|p| p.key.clone()).unwrap_or_default();
        let in_project = places.first().is_some_and(|p| p.project.is_some());
        let name = cx.new(|cx| {
            TextInput::new(window, cx).with_placeholder(if in_project {
                "Roadbook: the language"
            } else {
                "Rocket engines: the turbopump"
            })
        });
        let scope = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_style(InputStyle {
                    min_lines: 4,
                    ..InputStyle::textarea()
                })
                .with_placeholder(if in_project {
                    "I want to read and write charts, and review what agents write. Not the viewer."
                } else {
                    "I want to follow why engines use different cycles, and what limits a pump. Not the nozzle or the propellants."
                })
        });
        let docs = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("A link to the document, or its slug")
                .with_aria_label("The document's link or slug")
        });
        for input in [&name, &scope, &docs] {
            cx.subscribe(input, |this, _, e: &InputEvent, cx| match e {
                InputEvent::Submit(_) => this.submit(cx),
                InputEvent::Changed => cx.notify(),
                _ => {}
            })
            .detach();
        }
        name.update(cx, |n, cx| n.focus(window, cx));
        Self {
            app,
            client,
            places,
            place,
            name,
            scope,
            docs,
            existing: false,
            model: String::new(),
            build_model: String::new(),
            busy: false,
            error: None,
            on_close,
            _task: None,
        }
    }

    fn ready(&self, cx: &App) -> bool {
        let slug = guide_slug(&self.docs.read(cx).text());
        self.places.iter().any(|p| p.key == self.place)
            && !self.name.read(cx).text().trim().is_empty()
            && (!self.existing || !slug.is_empty())
            && !self.busy
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let Some(place) = self.places.iter().find(|p| p.key == self.place).cloned() else {
            return;
        };
        let mut subject = json!({
            "name": self.name.read(cx).text().trim(),
            "scope": self.scope.read(cx).text().trim(),
            "guide": if self.existing { json!(guide_slug(&self.docs.read(cx).text())) } else { json!(null) },
            "model": if self.model.is_empty() { serde_json::Value::Null } else { json!(self.model) },
            "build_model": if self.build_model.is_empty() { serde_json::Value::Null } else { json!(self.build_model) },
        });
        match (&place.project, &place.profile) {
            (Some(p), _) => subject["project_id"] = json!(p.id),
            (_, Some(p)) => subject["profile_id"] = json!(p.id),
            _ => return,
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let run = super::mutate(
            &self.client,
            &place.host,
            "learning.create",
            json!({ "subject": subject }),
        );
        self._task = Some(cx.spawn(async move |this, cx| {
            let r = run.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(v) => {
                        let id = v["id"].as_str().unwrap_or_default().to_owned();
                        let route = subject_route(
                            place.project.as_ref().map(|p| p.id.as_str()),
                            place.profile.as_ref().map(|p| p.name.as_str()),
                            &id,
                            None,
                        );
                        (this.on_close)(cx);
                        this.app.update(cx, |a, cx| a.go(&route, cx));
                    }
                    Err(e) => {
                        this.error = Some(if e.contains("duplicate") || e.contains("already") {
                            match &place.project {
                                Some(p) => format!("{} has a subject called that already.", p.name),
                                None => "You have a subject called that already.".into(),
                            }
                        } else {
                            e
                        })
                    }
                }
                cx.notify();
            });
        }));
    }
}

/// Sets one of the dialog's models.
type SetModel = Box<dyn Fn(&mut NewSubject, String)>;

/// Claude's aliases, as a model picker offers them (`modelOptions`), after `none` for the default.
fn model_options(none: String) -> Vec<SelectOption> {
    let mut out = vec![SelectOption::new("", none)];
    for m in ["fable", "opus", "sonnet", "haiku"] {
        let mut c = m.chars();
        let label: String = c
            .next()
            .map(|f| f.to_uppercase().chain(c).collect())
            .unwrap_or_default();
        out.push(SelectOption::new(m, label));
    }
    out
}

impl NewSubject {
    /// The model a thread in the place picked inherits: its project's, its profile's, its host's (`inheritedModel`).
    fn inherited(&self, cx: &App) -> Option<String> {
        let place = self.places.iter().find(|p| p.key == self.place)?;
        let board = &self.app.read(cx).board;
        let profile_id = place
            .project
            .as_ref()
            .map(|p| p.profile_id.clone())
            .or_else(|| place.profile.as_ref().map(|p| p.id.clone()))?;
        place
            .project
            .as_ref()
            .and_then(|p| p.model.clone())
            .or_else(|| {
                board
                    .profiles
                    .iter()
                    .find(|p| *p.host_id == *place.host && p.id == profile_id)
                    .and_then(|p| p.default_model.clone())
            })
            .or_else(|| {
                board
                    .host_settings
                    .get(place.host.as_str())
                    .and_then(|s| s.default_model.clone())
            })
    }
}

impl Render for NewSubject {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let close = self.on_close.clone();
        let close2 = close.clone();
        let in_project = self
            .places
            .iter()
            .find(|p| p.key == self.place)
            .is_some_and(|p| p.project.is_some());
        let ready = self.ready(cx);
        let radio = |on: bool, label: &'static str, cx: &mut Context<Self>| {
            let picked = self.existing == on;
            div()
                .id(SharedString::from(format!("docs-{on}")))
                .rounded_full()
                .border_1()
                .px(px(12.))
                .py(px(4.))
                .text_px(12.5)
                .line_height(px(18.75))
                .cursor_pointer()
                .map(|d| {
                    if picked {
                        d.border_color(theme::accent())
                            .bg(alpha(theme::accent(), 0.15))
                            .text_color(theme::fg())
                    } else {
                        d.border_color(theme::line())
                            .text_color(theme::muted())
                            .hover(|s| s.text_color(theme::fg()))
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.existing = on;
                    cx.notify();
                }))
                .child(label)
                .a11y(
                    huntaway_a11y::button(label)
                        .attr("role", "radio")
                        .checked(picked),
                )
        };
        let t1 = this.clone();
        let t2 = this.clone();
        let footer = modal_footer()
            .children(self.error.clone().map(error_box))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::new("new-subject-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(move |_, _, cx| close2(cx)),
                    )
                    .child(
                        Button::new("new-subject-start")
                            .primary()
                            .disabled(!ready)
                            .title(format!(
                                "Make it and start its thread ({})",
                                huntaway_widgets::controls::submit_keys()
                            ))
                            .label("Start learning")
                            .on_click(move |_, _, cx| {
                                let _ = t1.update(cx, |p, cx| p.submit(cx));
                            }),
                    ),
            );
        Modal::new("new-subject", huntaway_a11y::text("New subject"), move |_, cx| close(cx))
            .max_width(512.)
            .on_submit(move |_, cx| {
                let _ = t2.update(cx, |p, cx| p.submit(cx));
            })
            .footer(footer, 16.)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .when(self.places.len() > 1, |d| {
                        let this = this.clone();
                        d.child(
                            Field::new("Project")
                                .help(Help::new("ns-project", "Project").child(
                                    huntaway_a11y::text("A subject of a project is learnt from its repository: the agent reads the code, and checks your answers against it. One of no project is anything else you'd like to learn: the agent finds and reads sources for it."),
                                ))
                                .child(
                                    Select::new(
                                        "ns-place",
                                        self.place.clone(),
                                        self.places
                                            .iter()
                                            .map(|p| SelectOption::new(p.key.clone(), p.label.clone()))
                                            .collect(),
                                    )
                                    .aria_label("Project")
                                    .w_full()
                                    .on_change(move |v, _, cx| {
                                        let _ = this.update(cx, |p, cx| {
                                            p.place = v.to_string();
                                            cx.notify();
                                        });
                                    }),
                                ),
                        )
                    })
                    .child(
                        Field::new("Name")
                            .help(Help::new("ns-name", "Name").child(if in_project {
                                "One part of the project, small enough to learn in a few sittings: “Roadbook: the language”, not “Roadbook”. Its thread is called this too."
                            } else {
                                "One subject, small enough to learn in a few sittings: “Rocket engines: the turbopump”, not “Rocket engines”. Its thread is called this too."
                            }))
                            .child(self.name.clone()),
                    )
                    .child(
                        Field::new("What it should cover, and what for")
                            .help(Help::new("ns-scope", "What it should cover, and what for").child(
                                huntaway_a11y::text("In your own words: what's in and what's out, and what you want to be able to do afterwards. The agent proposes objectives from it, and you can correct them before it writes anything."),
                            ))
                            .child(div().pb(px(6.)).child(self.scope.clone())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_tw_xs()
                                            .text_color(theme::muted())
                                            .child(huntaway_a11y::text("Docs to work from")),
                                    )
                                    .child(Help::new("ns-docs", "Docs to work from").child(
                                        huntaway_a11y::text("The agent writes the subject's guide and publishes it on the subject's page: what it does, how it works, the real files in editors (for a project's subject) or worked examples from its sources, and the objectives. If a Docs document already covers the subject, give its link or its slug: the agent reads it first and works from it."),
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .child(radio(false, "None", cx))
                                    .child(radio(true, "A Docs document", cx))
                                    .a11y(
                                        huntaway_a11y::Node::new(huntaway_a11y::Role::Group)
                                            .name("Docs to work from")
                                            .attr("role", "radiogroup"),
                                    ),
                            )
                            .when(self.existing, |d| d.child(self.docs.clone())),
                    )
                    .child({
                        let (t1, t2) = (this.clone(), this.clone());
                        let none = match self.inherited(cx) {
                            Some(m) => format!("Default model ({m})"),
                            None => "Default model".to_string(),
                        };
                        let picker = |id: &'static str, title: &'static str, value: &str, options, f: SetModel, t: gpui::WeakEntity<Self>| {
                            Select::new(id, value.to_owned(), options)
                                .title(title)
                                .w_full()
                                .h(px(32.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(theme::line())
                                .bg(theme::panel())
                                .px(px(8.))
                                .text_px(12.5)
                                .on_change(move |v, _, cx| {
                                    let v = v.to_string();
                                    let _ = t.update(cx, |p, cx| {
                                        f(p, v);
                                        cx.notify();
                                    });
                                })
                        };
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Field::new("Thread's model")
                                        .help(Help::new("ns-model", "Thread's model").child(
                                            huntaway_a11y::text("The model you talk with in the subject's thread: it asks the questions, marks your answers and says what was right. A fast one keeps a sitting moving. Change it later beside the thread's message box."),
                                        ))
                                        .child(picker("ns-thread-model", "Thread's model", &self.model, model_options(none), Box::new(|p, v| p.model = v), t1)),
                                ),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Field::new("Guide and questions")
                                        .help(Help::new("ns-build-model", "Guide and questions").child(
                                            huntaway_a11y::text("The model that reads the code, writes the guide and prepares each question with its answer. The thread hands it that work as a subagent (learning-builder) and waits for it. “Same as the thread” has the thread do it all itself. Claude Code threads only."),
                                        ))
                                        .child(picker("ns-build", "Model for the guide and questions", &self.build_model, model_options("Same as the thread".into()), Box::new(|p, v| p.build_model = v), t2)),
                                ),
                            )
                    }),
            )
    }
}
