//! New subject (apps/web's `components/learning/NewSubject.tsx`): where it is (a project, or from a profile's page none),
//! its name, what it should cover, and a Docs document to work from. `learning.create` makes the subject and its thread
//! and starts it; the subject's page opens on it. HE-134: its two models, the thread's own (those of the config the
//! thread will run on) and the one its guide and questions are built on (Claude Code's threads only). HE-138: its
//! thread's effort, and other projects its thread reads too (optional).

use std::rc::Rc;

use futures::StreamExt as _;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Task, Window, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::Client;
use huntaway_client::board::{Board, HostItem};
use huntaway_client::query::{Query, QueryOptions};
use huntaway_editor::{InputEvent, InputStyle, Submit, TextArea, TextInput};
use huntaway_protocol::contracts::SUBJECT_PROJECTS_MAX;
use huntaway_protocol::domain::{Agent, Profile, Project};
use huntaway_widgets::controls::{Button, Field};
use huntaway_widgets::help::Help;
use huntaway_widgets::modal::{Modal, error_box, modal_footer};
use huntaway_widgets::narrow;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha};
use serde_json::json;

use super::text::{guide_slug, subject_route};
use crate::app::AppState;
use crate::harnesses::{self as hn, AgentModel};
use crate::project_chip::project_chip;

/// Where a new subject can be.
#[derive(Clone)]
struct Place {
    key: String,
    label: String,
    host: String,
    project: Option<HostItem<Project>>,
    profile: Option<HostItem<Profile>>,
}

impl Place {
    fn profile_id(&self) -> &str {
        match (&self.project, &self.profile) {
            (Some(p), _) => &p.profile_id,
            (None, Some(p)) => &p.id,
            (None, None) => "",
        }
    }
}

/// Which of the dialog's two models.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Thread,
    Build,
}

/// What the models and the effort are picked from: the config the thread will run on (the first its project offers, or
/// its profile's, as `learning.create` picks it), and the models that lists (None while they're read, or for Claude's).
struct Run {
    agent: Agent,
    models: Option<Vec<AgentModel>>,
}

impl Run {
    /// Whether the thread can build on another model (`hasBuilder`): Claude Code takes the builder.
    fn builds(&self) -> bool {
        self.agent == Agent::Claude
    }

    fn efforts(&self, model: &str) -> Vec<String> {
        hn::effort_options(Some(self.agent), self.models.as_deref(), model)
    }

    /// The picks as `learning.create` takes them: its `model`, `build_model` and `effort`. One left from another
    /// place's agent isn't this one's to run.
    fn picked(&self, model: &str, build_model: &str, effort: &str) -> [Option<String>; 3] {
        let own = if self.builds() {
            model
        } else {
            hn::own_model_pick(model, self.models.as_deref())
        };
        let build = if self.builds() { build_model } else { "" };
        let efforts = self.efforts(model);
        [
            own,
            build,
            efforts
                .iter()
                .find(|e| *e == effort)
                .map_or("", String::as_str),
        ]
        .map(|v| (!v.is_empty()).then(|| v.to_owned()))
    }
}

/// The other projects of its profile, on its host, a subject at `place` may read (HE-138): not archived, nor its own.
fn other_projects(board: &Board, place: &Place) -> Vec<HostItem<Project>> {
    let own = place.project.as_ref().map(|p| p.id.as_str());
    board
        .projects
        .iter()
        .filter(|p| {
            *p.host_id == *place.host
                && p.profile_id == place.profile_id()
                && Some(p.id.as_str()) != own
        })
        .cloned()
        .collect()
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
    /// "Specific model…": the model typed in a field in its picker's place, while it is.
    typing: Option<(Which, Entity<TextInput>)>,
    /// A Codex or ACP config's models, read while its place is the one picked: its host and id.
    listed: Option<(String, String, Query, Task<()>)>,
    /// The thread's effort: "" for the host's default.
    effort: String,
    /// The other projects picked to read, by id.
    picked: Vec<String>,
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
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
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
            typing: None,
            listed: None,
            effort: String::new(),
            picked: vec![],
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
        let [model, build_model, effort] =
            self.run(&place, cx)
                .picked(&self.model, &self.build_model, &self.effort);
        let reads: Vec<String> = other_projects(&self.app.read(cx).board, &place)
            .iter()
            .filter(|p| self.picked.contains(&p.id))
            .map(|p| p.id.clone())
            .collect();
        let mut subject = json!({
            "name": self.name.read(cx).text().trim(),
            "scope": self.scope.read(cx).text().trim(),
            "guide": if self.existing { json!(guide_slug(&self.docs.read(cx).text())) } else { json!(null) },
            "model": model,
            "build_model": build_model,
            "effort": effort,
            "projects": reads,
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

impl NewSubject {
    /// What the thread of a subject at `place` runs on, reading its config's models if it lists its own.
    fn run(&mut self, place: &Place, cx: &mut Context<Self>) -> Run {
        let board = self.app.read(cx).board.clone();
        let configs = crate::task::model::available_configs(
            &board,
            &place.host,
            place.profile_id(),
            place.project.as_ref().map(|p| &*p.item),
        );
        let Some(config) = configs.first().filter(|c| hn::lists_models(c.agent)) else {
            self.listed = None;
            return Run {
                agent: Agent::Claude,
                models: None,
            };
        };
        if !self
            .listed
            .as_ref()
            .is_some_and(|(h, id, ..)| *h == place.host && *id == config.id)
        {
            let query = self.client.query(
                &place.host,
                "configs.models",
                json!({ "id": config.id }),
                QueryOptions::default(),
            );
            let mut changes = query.state.changes();
            let follow = cx.spawn(async move |this, cx| {
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            });
            self.listed = Some((place.host.clone(), config.id.clone(), query, follow));
        }
        let answer = self
            .listed
            .as_ref()
            .and_then(|(_, _, q, _)| q.state.get().value)
            .and_then(Result::ok);
        Run {
            agent: config.agent,
            models: answer.as_ref().map(AgentModel::list),
        }
    }

    /// The model a thread at `place` inherits: its project's, its profile's, its host's (`inheritedModel`).
    fn inherited(&self, place: &Place, run: &Run, cx: &App) -> Option<String> {
        let board = &self.app.read(cx).board;
        let profile = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *place.host && p.id == place.profile_id());
        hn::inherited_model(
            Some(run.agent),
            run.models.as_deref(),
            &[
                place.project.as_ref().and_then(|p| p.model.clone()),
                profile.and_then(|p| p.default_model.clone()),
                board
                    .host_settings
                    .get(place.host.as_str())
                    .and_then(|s| s.default_model.clone()),
            ],
        )
    }

    fn model_mut(&mut self, which: Which) -> &mut String {
        match which {
            Which::Thread => &mut self.model,
            Which::Build => &mut self.build_model,
        }
    }

    /// "Specific model…": a field in the picker's place, until it's left or Enter (ModelPicker's `editing`).
    fn type_model(
        &mut self,
        which: Which,
        title: &'static str,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = self.model_mut(which).clone();
        let field = cx.new(|cx| {
            let mut style = InputStyle::field();
            style.font_family = theme::MONO.into();
            style.font_size = px(12.);
            style.height = Some(px(28.));
            TextInput::new(window, cx)
                .with_style(style)
                .with_text(&value)
                .with_placeholder(placeholder)
                .with_aria_label(title)
        });
        field.update(cx, |f, cx| f.focus(window, cx));
        cx.subscribe(&field, move |this, field, e: &InputEvent, cx| {
            match e {
                InputEvent::Changed => {
                    *this.model_mut(which) = field.read(cx).text().trim().to_owned();
                }
                InputEvent::Submit(Submit::SecondaryEnter) => this.submit(cx),
                // Enter confirms the model rather than submitting the dialog.
                InputEvent::Submit(_) | InputEvent::Blurred => {
                    if this.typing.as_ref().is_some_and(|(_, f)| *f == field) {
                        this.typing = None;
                    }
                }
                _ => return,
            }
            cx.notify();
        })
        .detach();
        self.typing = Some((which, field));
        cx.notify();
    }

    /// One of the two models' pickers (ModelPicker.tsx), `none` first for the default.
    fn model_picker(
        &self,
        which: Which,
        title: &'static str,
        none: String,
        run: &Run,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some((_, field)) = self.typing.as_ref().filter(|(w, _)| *w == which) {
            return div().w(px(208.)).child(field.clone()).into_any_element();
        }
        let (value, agent) = match which {
            Which::Thread => (&self.model, run.agent),
            Which::Build => (&self.build_model, Agent::Claude),
        };
        let mut options = vec![SelectOption::new("", none)];
        options.extend(
            hn::model_options(agent, run.models.as_deref())
                .into_iter()
                .map(|(id, label)| SelectOption::new(id, label)),
        );
        if !value.is_empty() && !options.iter().any(|o| o.value.as_ref() == value) {
            options.push(SelectOption::new(value.clone(), value.clone()));
        }
        options.push(SelectOption::new("__custom", "Specific model…"));
        let placeholder = match agent {
            Agent::Codex => "model id, e.g. gpt-6.1-sol",
            Agent::Acp => "model id, as the agent lists it",
            Agent::Claude => "model id, e.g. claude-opus-5-5",
        };
        let id = match which {
            Which::Thread => "ns-thread-model",
            Which::Build => "ns-build",
        };
        let this = cx.entity().downgrade();
        Select::new(id, value.clone(), options)
            .title(title)
            .map(picker_style)
            .on_change(move |v, window, cx| {
                let _ = this.update(cx, |p, cx| {
                    if v.as_ref() == "__custom" {
                        p.type_model(which, title, placeholder, window, cx);
                    } else {
                        *p.model_mut(which) = v.to_string();
                        cx.notify();
                    }
                });
            })
            .into_any_element()
    }

    /// The thread's effort: the model's, after the host's default.
    fn effort_picker(&self, place: &Place, run: &Run, cx: &mut Context<Self>) -> Select {
        let default = self
            .app
            .read(cx)
            .board
            .host_settings
            .get(place.host.as_str())
            .and_then(|s| s.default_effort)
            .map_or_else(
                || "Default effort".to_owned(),
                |e| format!("Default effort ({})", e.as_str()),
            );
        let mut options = vec![SelectOption::new("", default)];
        options.extend(
            run.efforts(&self.model)
                .into_iter()
                .map(|e| SelectOption::new(e.clone(), e)),
        );
        let this = cx.entity().downgrade();
        Select::new("ns-effort", self.effort.clone(), options)
            .aria_label("Thread's effort")
            .map(picker_style)
            .on_change(move |v, _, cx| {
                let _ = this.update(cx, |p, cx| {
                    p.effort = v.to_string();
                    cx.notify();
                });
            })
    }

    /// The thread's model and effort and (Claude Code's) the guide's model, two to a row, or one in the narrow layout;
    /// then the other projects it may read.
    fn picks(&mut self, place: &Place, narrow: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let run = self.run(place, cx);
        let none = match self.inherited(place, &run, cx) {
            Some(m) => format!("Default model ({m})"),
            None => "Default model".to_owned(),
        };
        let mut fields = vec![
            Field::new("Thread's model")
                .help(Help::new("ns-model", "Thread's model").child(
                    huntaway_a11y::text("The model you talk with in the subject's thread: it asks the questions, marks your answers and says what was right. A fast one keeps a sitting moving. Change it later beside the thread's message box."),
                ))
                .child(self.model_picker(Which::Thread, "Thread's model", none, &run, cx)),
            Field::new("Thread's effort")
                .help(Help::new("ns-effort-help", "Thread's effort").child(
                    huntaway_a11y::text("How hard the thread's model thinks before it answers. Change it later beside the thread's message box."),
                ))
                .child(self.effort_picker(place, &run, cx)),
        ];
        if run.builds() {
            fields.push(
                Field::new("Guide and questions")
                    .help(Help::new("ns-build-model", "Guide and questions").child(
                        huntaway_a11y::text("The model that reads the code, writes the guide and prepares each question with its answer. The thread hands it that work as a subagent (learning-builder) and waits for it. “Same as the thread” has the thread do it all itself. Claude Code threads only."),
                    ))
                    .child(self.model_picker(
                        Which::Build,
                        "Model for the guide and questions",
                        "Same as the thread".into(),
                        &run,
                        cx,
                    )),
            );
        }
        let columns = if narrow { 1 } else { 2 };
        let mut rows = div().flex().flex_col().gap(px(12.));
        let mut fields = fields.into_iter().peekable();
        while fields.peek().is_some() {
            let row: Vec<_> = fields.by_ref().take(columns).collect();
            let blank = columns - row.len();
            rows = rows.child(
                div()
                    .flex()
                    .gap(px(12.))
                    .children(row.into_iter().map(|f| div().flex_1().min_w_0().child(f)))
                    .children((0..blank).map(|_| div().flex_1().min_w_0())),
            );
        }
        let mut out = vec![rows.into_any_element()];
        out.extend(self.projects_to_read(place, cx));
        out
    }

    /// HE-138: the other projects of the profile its thread may read, each a button; None when there are none.
    fn projects_to_read(&self, place: &Place, cx: &mut Context<Self>) -> Option<AnyElement> {
        let others = other_projects(&self.app.read(cx).board, place);
        if others.is_empty() {
            return None;
        }
        let max = SUBJECT_PROJECTS_MAX as usize;
        let reads = others
            .iter()
            .filter(|p| self.picked.contains(&p.id))
            .count();
        let full = reads >= max;
        let this = cx.entity().downgrade();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().text_tw_xs().text_color(theme::muted()).child(
                            huntaway_a11y::text(if place.project.is_some() {
                                "Other projects to read"
                            } else {
                                "Projects to read"
                            }),
                        ))
                        .child(
                            div()
                                .text_tw_xs()
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text("optional")),
                        )
                        .child(Help::new("ns-reads", "Projects to read").child(
                            huntaway_a11y::text("Projects whose code the agent reads too: where the subject is used, or examples of it. It reads them and never changes them. None is fine: the subject's own project, if it has one, is read anyway."),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(others.iter().map(|p| {
                            let (this, id) = (this.clone(), p.id.clone());
                            project_chip(
                                "reads",
                                p,
                                self.picked.contains(&p.id),
                                full.then(|| format!("A subject reads {max} other projects at most")),
                                move |_, _, cx| {
                                    let _ = this.update(cx, |s, cx| {
                                        match s.picked.iter().position(|x| *x == id) {
                                            Some(i) => drop(s.picked.remove(i)),
                                            None => s.picked.push(id.clone()),
                                        }
                                        cx.notify();
                                    });
                                },
                            )
                        }))
                        .a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Group)
                                .name("Projects to read"),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// A picker as wide as its field (`MODEL_CLASS`).
fn picker_style(s: Select) -> Select {
    s.w_full()
        .h(px(32.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::panel())
        .px(px(8.))
        .text_px(12.5)
}

impl Render for NewSubject {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let close = self.on_close.clone();
        let close2 = close.clone();
        let place = self.places.iter().find(|p| p.key == self.place).cloned();
        let in_project = place.as_ref().is_some_and(|p| p.project.is_some());
        let picks = place.map(|place| self.picks(&place, narrow(window), cx));
        let ready = self.ready(cx);
        let radio = |on: bool, label: &'static str, cx: &mut Context<Self>| {
            let picked = self.existing == on;
            div()
                .id(SharedString::from(format!("docs-{on}")))
                .map(huntaway_widgets::focus::button)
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
                    .children(picks.into_iter().flatten()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pick_left_from_another_places_agent_isnt_sent() {
        let some = |v: &str| Some(v.to_owned());
        let claude = Run {
            agent: Agent::Claude,
            models: None,
        };
        assert_eq!(claude.picked("", "", ""), [None, None, None]);
        assert_eq!(
            claude.picked("haiku", "opus", "high"),
            [some("haiku"), some("opus"), some("high")]
        );
        // Claude has no `minimal`.
        assert_eq!(claude.picked("", "", "minimal"), [None, None, None]);
        let codex = Run {
            agent: Agent::Codex,
            models: Some(vec![AgentModel {
                id: "gpt-6.1-sol".into(),
                name: "Sol".into(),
                is_default: true,
                efforts: vec!["minimal".into(), "low".into()],
            }]),
        };
        assert_eq!(codex.picked("haiku", "opus", "high"), [None, None, None]);
        assert_eq!(
            codex.picked("gpt-6.1-sol", "opus", "minimal"),
            [some("gpt-6.1-sol"), None, some("minimal")]
        );
    }
}
