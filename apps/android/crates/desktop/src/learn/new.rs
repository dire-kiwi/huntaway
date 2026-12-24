//! A new subject (apps/web/src/components/learning/NewSubject.tsx): what it is, how far it goes, and what it is learnt from.

use std::rc::Rc;

use huntaway_client::logic::learning::{READS_MOST, doc_slug};
use huntaway_client::logic::models as rules;
use huntaway_client::model::{Config, Project};
use rune::tok::TextStyle;
use rune::{Color, El, TextEdit, Tx, col, row, text};
use serde_json::{Value, json};

use super::{Whose, teaches, visit};
use crate::form::{self, At, Named, Offers};
use crate::models::{self, Runs};
use crate::settings::{self, Dialog, Sheet, field, help};
use crate::state::State;
use crate::theme::{self, type_};
use crate::{icons, ui};

const ACT: &str = "subject/new";
const NAME: &str = "subject/name";

pub const BUILD_MODEL: &str = "The model that reads the code, writes the guide and prepares each question with its answer. The thread hands it that work as a subagent (learning-builder) and waits for it. “Same as the thread” has the thread do it all itself. Claude Code threads only.";
const DOCS: &str = "The agent writes the subject's guide and publishes it on the subject's page: what it does, how it works, the real files in editors (for a project's subject) or worked examples from its sources, and the objectives. If a Docs document already covers the subject, give its link or its slug: the agent reads it first and works from it.";
const READS: &str = "Projects whose code the agent reads too: where the subject is used, or examples of it. It reads them and never changes them. None is fine: the subject's own project, if it has one, is read anyway.";

/// Where a subject can be: in a project, or in none of a profile's.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    key: String,
    label: String,
    host: String,
    /// The profile, by its id and its name.
    profile: (String, String),
    project: Option<String>,
}

#[derive(Default)]
pub struct Form {
    places: Vec<Place>,
    place: String,
    name: TextEdit,
    scope: TextEdit,
    /// There is a document to work from.
    existing: bool,
    doc: TextEdit,
    runs: Runs,
    build: Named,
    reads: Vec<String>,
}

impl Form {
    fn place(&self) -> Option<&Place> {
        self.places.iter().find(|p| p.key == self.place)
    }

    fn ready(&self) -> bool {
        self.place().is_some() && !self.name.text.trim().is_empty() && (!self.existing || !doc_slug(&self.doc.text).is_empty())
    }
}

pub fn begin(s: &mut State, whose: &Whose, tx: &mut Tx) {
    open(s, whose);
    tx.focus_when_shown(NAME, false);
}

/// The dialog with something written in it, for a scene: of the profile that is shown.
pub fn written(s: &mut State, name: &str, scope: &str) {
    let whose = Whose::Profile(s.profile().unwrap_or_default().to_owned());
    open(s, &whose);
    (s.learn.new.name, s.learn.new.scope, s.learn.new.existing) = (TextEdit::new(name), TextEdit::new(scope), true);
}

fn open(s: &mut State, whose: &Whose) {
    let mut places = Vec::new();
    let name_of = |host: &str, id: &str| s.board.profiles.iter().find(|p| p.host_id == host && p.id == id).map(|p| p.name.clone()).unwrap_or_default();
    let of = |p: &Project| Place {
        key: format!("{}:{}", p.host_id, p.id),
        label: p.name.clone(),
        host: p.host_id.clone(),
        profile: (p.profile_id.clone(), name_of(&p.host_id, &p.profile_id)),
        project: Some(p.id.clone()),
    };
    match whose {
        Whose::Project { host, id } => places.extend(s.project(host, id).map(of)),
        Whose::Profile(name) => {
            let own: Vec<_> = s.board.profiles.iter().filter(|p| p.name == *name && s.host(&p.host_id).is_some_and(teaches)).collect();
            places.extend(own.iter().map(|p| {
                let on = s.host(&p.host_id).map_or(p.host_id.as_str(), |h| h.name.as_str());
                let label = if own.len() > 1 { format!("No project ({on})") } else { "No project".to_owned() };
                Place { key: format!("none:{}:{}", p.host_id, p.id), label, host: p.host_id.clone(), profile: (p.id.clone(), p.name.clone()), project: None }
            }));
            places.extend(s.board.projects.iter().filter(|p| own.iter().any(|o| o.host_id == p.host_id && o.id == p.profile_id)).map(of));
        }
    }
    let place = places.first().map(|p| p.key.clone()).unwrap_or_default();
    s.learn.new = Form { places, place, ..Form::default() };
    s.settings.acts.remove(ACT);
    settings::open(s, Dialog::Subject);
}

/// The agent that a subject's thread runs with, unless another is picked there later.
fn config<'a>(s: &'a State, of: &Place) -> Option<&'a Config> {
    let project = of.project.as_ref().and_then(|id| s.project(&of.host, id));
    rules::available(&s.board, &of.host, &of.profile.0, project).into_iter().next()
}

/// Whether an agent hands the guide and the questions to another model.
pub fn builds(config: Option<&Config>) -> bool {
    config.is_none_or(|c| c.agent.is_empty() || c.agent == "claude")
}

/// The other projects that the subject's agent could read.
fn others<'a>(s: &'a State, of: &Place) -> Vec<&'a Project> {
    s.board.projects.iter().filter(|p| p.host_id == of.host && p.profile_id == of.profile.0 && Some(&p.id) != of.project.as_ref()).collect()
}

fn go(s: &mut State) {
    let form = &s.learn.new;
    let (Some(place), true, false) = (form.place().cloned(), form.ready(), settings::busy(s, ACT)) else { return };
    let Some(client) = s.client.clone() else { return };
    let config = config(s, &place);
    let builds = builds(config);
    let efforts = rules::efforts(config, &models::listed(s, config), form.runs.model.said());
    let reads: Vec<&str> = others(s, &place).into_iter().filter(|p| form.reads.contains(&p.id)).map(|p| p.id.as_str()).collect();
    let mut subject = json!({
        "name": form.name.text.trim(),
        "scope": form.scope.text.trim(),
        "guide": form.existing.then(|| doc_slug(&form.doc.text)),
        "model": form.runs.model.value(),
        "build_model": form.build.value().filter(|_| builds),
        "effort": form.runs.effort().filter(|e| efforts.iter().any(|x| x == e)),
        "projects": reads,
    });
    let (of, id) = place.project.as_ref().map_or(("profile_id", &place.profile.0), |id| ("project_id", id));
    subject[of] = json!(id);
    let answer = client.call(&place.host, "learning.create", json!({ "subject": subject }));
    s.settings.acts.entry(ACT.into()).or_default().begin();
    s.when(answer, move |s, answer, _| {
        let why = answer.as_ref().err().map(|why| match &place.project {
            _ if why.tag != "Conflict" => why.text.clone(),
            Some(_) => format!("{} has a subject called that already.", place.label),
            None => "You have a subject called that already.".to_owned(),
        });
        s.settings.acts.entry(ACT.into()).or_default().end(why);
        let Some(id) = answer.ok().and_then(|a| a.get("id").and_then(Value::as_str).map(str::to_owned)) else { return };
        s.reread(&["learning.subjects"]);
        // It was left meanwhile: it is on the page then, and nobody asked to be taken to it.
        if !settings::is_open(s, &Dialog::Subject) {
            return;
        }
        settings::shut(s, &Dialog::Subject);
        let whose = place.project.map_or(Whose::Profile(place.profile.1), |id| Whose::Project { host: place.host.clone(), id });
        visit(s, &whose, &place.host, &id, None);
    });
}

/// What the guide and the questions are made with.
pub fn build_model(key: &str, now: &Named, at: At<Named>) -> El {
    let offers = Offers {
        key,
        label: "Model for the guide and questions",
        lines: rules::options(None, &[]),
        none: "Same as the thread".to_owned(),
        other: "Specific model…",
        hint: rules::placeholder(None),
    };
    form::named(offers, now, at)
}

/// A question about the form, and what it stands over.
fn titled(title: &str, more: Option<&str>, said: &'static str, body: El) -> El {
    let more = more.map(|m| text(m.to_owned()).font(type_::SMALL).color(theme::faint()));
    let name = text(title.to_owned()).font(type_::SMALL).color(theme::muted());
    col().key(title.to_owned()).w_full().gap(8.0).child(row().items_center().gap(6.0).child(name).children(more).child(help(title, said))).child(body)
}

fn reads(form: &Form, others: &[&Project]) -> El {
    let picked = others.iter().filter(|p| form.reads.contains(&p.id)).count();
    let one = |p: &&Project| {
        let on = form.reads.contains(&p.id);
        let full = !on && picked >= READS_MOST;
        let why = if full { format!("A subject reads {READS_MOST} other projects at most") } else { p.repo_path.clone() };
        let id = p.id.clone();
        let look = ui::tap(format!("subject/reads/{}", p.id), p.name.clone()).a11y_selected(on).h(24.0).max_w(224.0).px(6.0).gap(4.0).radius(6.0);
        look.fill(if on { theme::accent().alpha(0.15) } else { Color::TRANSPARENT })
            .border(1.0, if on { theme::accent().alpha(0.5) } else { theme::line() })
            .hover(theme::hover())
            .disabled(full)
            .help(why)
            .children(on.then(|| ui::icon(&icons::CHECK, 11.0, theme::accent())))
            .child(text(p.key.clone()).font(TextStyle::new(11.0, 400.0).mono()).color(theme::faint()))
            .child(text(p.name.clone()).font(type_::SMALL).color(if on { theme::fg() } else { theme::muted() }).shrink().truncate())
            .on_press(move |s: &mut State| {
                let reads = &mut s.learn.new.reads;
                if let Some(at) = reads.iter().position(|x| *x == id) {
                    reads.remove(at);
                } else {
                    reads.push(id.clone());
                }
            })
    };
    row().key("reads").role("group").label("Projects to read").w_full().flex_wrap().gap(6.0).children(others.iter().map(one))
}

pub fn view(s: &State, height: f32) -> El {
    let form = &s.learn.new;
    let place = form.place();
    let project = place.and_then(|p| s.project(&p.host, p.project.as_ref()?));
    let config = place.and_then(|p| config(s, p));
    let (example, about) = if project.is_some() {
        (
            "Roadbook: the language",
            "One part of the project, small enough to learn in a few sittings: “Roadbook: the language”, not “Roadbook”. Its thread is called this too.",
        )
    } else {
        (
            "Rocket engines: the turbopump",
            "One subject, small enough to learn in a few sittings: “Rocket engines: the turbopump”, not “Rocket engines”. Its thread is called this too.",
        )
    };
    let covers = if project.is_some() {
        "I want to read and write charts, and review what agents write. Not the viewer."
    } else {
        "I want to follow why engines use different cycles, and what limits a pump. Not the nozzle or the propellants."
    };
    let mut body = Vec::new();
    if form.places.len() > 1 {
        let lines = form.places.iter().map(|p| (p.key.clone(), p.label.clone())).collect();
        let select = form::select("subject/place", "Project", lines, &form.place, |s, id| id.clone_into(&mut s.learn.new.place)).w_full();
        body.push(field(
            "Project",
            "A subject of a project is learnt from its repository: the agent reads the code, and checks your answers against it. One of no project is anything else you'd like to learn: the agent finds and reads sources for it.",
            select,
        ));
    }
    body.push(field("Name", about, form::input(NAME, "Name", example, &form.name).on_edit(|s: &mut State| &mut s.learn.new.name)));
    body.push(field(
        "What it should cover, and what for",
        "In your own words: what's in and what's out, and what you want to be able to do afterwards. The agent proposes objectives from it, and you can correct them before it writes anything.",
        ui::input("subject/scope", "What it should cover, and what for", covers, &form.scope).min_h(96.0).on_edit(|s: &mut State| &mut s.learn.new.scope),
    ));
    let now = if form.existing { "doc" } else { "none" };
    let which = form::segments("subject/docs", "Docs to work from", &[("none", "None"), ("doc", "A Docs document")], now, |s, id| {
        s.learn.new.existing = id == "doc";
    });
    let link = form.existing.then(|| {
        form::input("subject/doc", "The document's link or slug", "A link to the document, or its slug", &form.doc)
            .on_edit(|s: &mut State| &mut s.learn.new.doc)
    });
    body.push(titled("Docs to work from", None, DOCS, col().w_full().items_start().gap(8.0).child(which).children(link)));
    let host = place.and_then(|p| s.host(&p.host)).map(|h| &h.settings);
    let profile = place.and_then(|p| s.board.profiles.iter().find(|x| x.host_id == p.host && x.id == p.profile.0)).and_then(|p| p.default_model.as_deref());
    let inherits = [project.and_then(|p| p.model.as_deref()), profile, host.and_then(|h| h.default_model.as_deref())];
    let default = host.and_then(|h| h.default_effort.as_deref());
    let [model, effort] = models::fields(s, "subject", config, &form.runs, &inherits, default, Rc::new(|s| Some(&mut s.learn.new.runs)));
    let model = field(
        "Thread's model",
        "The model you talk with in the subject's thread: it asks the questions, marks your answers and says what was right. A fast one keeps a sitting moving. Change it later beside the thread's message box.",
        model,
    );
    let effort = field("Thread's effort", "How hard the thread's model thinks before it answers. Change it later beside the thread's message box.", effort);
    body.push(row().key("runs").w_full().items_start().gap(12.0).child(model.w(0.0).grow(1.0)).child(effort.w(0.0).grow(1.0)));
    if builds(config) {
        let picker = build_model("subject/build", &form.build, Rc::new(|s| Some(&mut s.learn.new.build)));
        body.push(field("Guide and questions", BUILD_MODEL, picker));
    }
    if let Some(others) = place.map(|p| others(s, p)).filter(|o| !o.is_empty()) {
        let title = if project.is_some() { "Other projects to read" } else { "Projects to read" };
        body.push(titled(title, Some("optional"), READS, reads(form, &others)));
    }
    Sheet { key: ACT, title: "New subject", width: 540.0, body, left: None, does: "Start learning", off: !form.ready(), act: ACT, save: go }.view(s, height)
}
