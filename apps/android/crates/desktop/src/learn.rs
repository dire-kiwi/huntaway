//! What an agent teaches: the subjects of a project or of a profile (apps/web/src/components/learning: LearnPage.tsx,
//! NewSubject.tsx), and each one's own page.

pub mod editor;
pub mod guide;
mod new;
pub mod server;
pub mod subject;

use std::collections::HashSet;
use std::rc::Rc;

use huntaway_client::logic::kanban::{Scope, time_ago};
use huntaway_client::logic::learning::{Detail, Levels, Subject, listed};
use huntaway_client::logic::sidebar::profile_of;
use huntaway_client::model::{Host, Profile, Status};
use rune::tok::TextStyle;
use rune::{Color, El, Tx, col, el, row, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::gallery::{crumb, frame, nothing};
use crate::page::Page;
use crate::reads::Got;
use crate::settings::{self, help};
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, sidebar};

pub use new::{view as new_view, written as new_written};

/// The experiment that this is.
const NAME: &str = "learning";
const WITHOUT: &str = "It's switched off there (its Settings → Experiments), or its Huntaway is older than Learning and needs an update.";
const ABOUT: &str = "An agent teaches you one subject, then questions you on it, one question at a time, until the board's rule says you know it. A subject is a part of a project, where each answer is checked against the code, or anything else you'd like to learn (from the profile's Learn page), where it's checked against sources the agent reads. Each subject has its own thread and record, so you can stop and carry on later, and learn several at once.";

/// Whose subjects a page has: a project's, or all of the profile of this name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Whose {
    Project { host: String, id: String },
    Profile(String),
}

impl Whose {
    pub fn scope(&self) -> Scope {
        match self {
            Self::Project { host, id } => Scope::Project { host: host.clone(), id: id.clone() },
            Self::Profile(name) => Scope::Profile(name.clone()),
        }
    }

    pub fn page(&self) -> Page {
        Page::Learn(self.clone())
    }
}

#[derive(Default)]
pub struct Ui {
    /// What was unfolded, by its key.
    open: HashSet<String>,
    new: new::Form,
    subject: subject::Ui,
    pub guide: guide::Ui,
    pub editors: editor::Ui,
    pub servers: server::Ui,
}

impl Ui {
    /// Has what is at `key` open, for a scene.
    pub fn unfold(&mut self, key: &str) {
        self.open.insert(key.to_owned());
    }

    /// Folds or unfolds what is at `key`.
    fn turn(&mut self, key: &str) {
        if !self.open.remove(key) {
            self.open.insert(key.to_owned());
        }
    }
}

pub fn is_on(s: &State) -> bool {
    s.experiment(NAME)
}

/// Whether `host` has it, and has it switched on.
pub fn teaches(host: &Host) -> bool {
    host.settings.experiments.iter().any(|e| e == NAME)
}

/// The line of the sidebar.
pub fn entry(s: &State, profile: &str) -> Option<El> {
    let page = Page::Learn(Whose::Profile(profile.to_owned()));
    let on = s.page == page;
    let mark = ui::icon(&icons::GRADUATION_CAP, 15.0, if on { theme::fg() } else { theme::muted() });
    let line = sidebar::item("learn".into(), "Learn", on, mark, None).help(format!("{profile}'s subjects, in every project"));
    is_on(s).then(|| line.on_press(move |s: &mut State| s.visit(page.clone())))
}

/// Shows a subject: its thread, or a page of its guide.
pub fn visit(s: &mut State, whose: &Whose, host: &str, id: &str, guide: Option<String>) {
    let guided = guide.is_some();
    let page = Page::Subject { whose: whose.clone(), host: host.to_owned(), id: id.to_owned(), guide };
    if matches!(&s.page, Page::Subject { host: h, id: i, .. } if h == host && i == id) {
        // Its thread stays open behind its guide.
        s.page = page;
        s.task.tab = (!guided).then_some(crate::task::Tab::Thread);
        s.keep_place();
    } else {
        s.visit(page);
    }
}

/// Where the thread of a subject is shown.
pub fn page_of(s: &State, t: &huntaway_client::model::Task) -> Option<Page> {
    let id = t.learning_subject_id.as_ref().filter(|_| t.task_type.as_deref() == Some(NAME))?;
    if matches!(&s.page, Page::Subject { host, id: shown, .. } if *host == t.host_id && shown == id) {
        return Some(s.page.clone());
    }
    let whose = match &t.project_id {
        Some(project) => Whose::Project { host: t.host_id.clone(), id: project.clone() },
        None => Whose::Profile(profile_of(&s.board, &t.host_id, &t.profile_id)?.to_owned()),
    };
    Some(Page::Subject { whose, host: t.host_id.clone(), id: id.clone(), guide: None })
}

/// The thread of a subject, by the board or by what the host says of it.
pub fn thread_of(s: &State, host: &str, id: &str) -> Option<TaskRef> {
    s.board.tasks.values().find(|t| t.host_id == host && t.learning_subject_id.as_deref() == Some(id)).map(|t| TaskRef::of(t))
}

pub fn detail(s: &State, host: &str, id: &str) -> Got<Detail> {
    s.read_as(host, "learning.subject", json!({ "id": id }), None)
}

/// A tag of a status or a level.
fn pill(what: &str, ink: Color) -> El {
    ui::tag(what, ink, ink.alpha(0.14)).key(what.to_owned())
}

fn status(of: &Subject) -> El {
    pill(
        of.status_said(),
        match of.status.as_str() {
            "known" => theme::green(),
            "paused" => theme::muted(),
            _ => theme::status(Status::InProgress),
        },
    )
}

fn level_ink(level: &str) -> Color {
    match level {
        "solid" => theme::green(),
        "shaky" => theme::amber(),
        _ => theme::muted(),
    }
}

/// How much of a subject is known, `width` points wide.
fn bar(of: Levels, width: f32) -> El {
    let total = of.solid + of.shaky + of.new;
    let part = |(name, n): (&str, u32)| {
        let ink = if name == "new" { theme::faint().alpha(0.35) } else { level_ink(name) };
        el().key(name.to_owned()).h(6.0).w(width * n as f32 / total.max(1) as f32).fill(ink)
    };
    row().key("levels").w(width).h(6.0).clip_rounded(3.0).fill(theme::raised()).children(of.all().into_iter().filter(|(_, n)| *n > 0).map(part))
}

fn small(said: impl Into<String>, ink: Color) -> El {
    text(said.into()).font(type_::SMALL).color(ink)
}

/// Its levels, when it was sat last, and where it can be read.
fn facts(s: &State, whose: &Whose, host: &str, of: &Subject) -> Vec<El> {
    let sat = of.last_asked_at.as_ref().map_or_else(|| "Not sat yet".to_owned(), |at| format!("Last sat {}", time_ago(at, s.now)));
    let link = |key: String, title: &str, glyph, ink| {
        ui::tap(key, title.to_owned()).role("link").gap(4.0).hover_brightness(1.3).child(ui::icon(glyph, 12.0, ink)).child(small(title, ink))
    };
    let (at, on, id) = (whose.clone(), host.to_owned(), of.id.clone());
    let guide = if of.guide_at.is_some() {
        link(format!("subject/{}/guide", of.id), "Guide", &icons::BOOK_OPEN, theme::accent())
            .on_press(move |s: &mut State| visit(s, &at, &on, &id, Some(String::new())))
    } else {
        row().key("guide").items_center().gap(4.0).child(ui::icon(&icons::BOOK_OPEN, 12.0, theme::faint())).child(small("No guide yet", theme::faint()))
    };
    let docs = of.guide.as_ref().filter(|g| !g.is_empty()).map(|slug| {
        let page = Page::Plugin { id: "docs".into(), path: format!("{}/d/{slug}", of.profile_id) };
        link(format!("subject/{}/docs", of.id), "Docs", &icons::FILE_TEXT, theme::faint())
            .help("The Docs document it refers to")
            .on_press(move |s: &mut State| s.visit(page.clone()))
    });
    [small(of.levels.said(), theme::muted()).key("said"), small(sat, theme::muted()).key("sat"), guide].into_iter().chain(docs).collect()
}

/// Where subjects are asked for.
struct Source {
    host: String,
    payload: Value,
}

pub fn view(s: &State, whose: &Whose, width: f32) -> El {
    let wide = (width - 48.0).min(720.0);
    let own: Vec<&Profile> = match whose {
        Whose::Profile(name) => s.board.profiles.iter().filter(|p| p.name == *name).collect(),
        Whose::Project { .. } => Vec::new(),
    };
    let has = |host: &str| s.host(host).is_some_and(teaches);
    let (crumb_said, sources, without) = match whose {
        Whose::Project { host, id } => {
            let name = s.project(host, id).map_or("Project", |p| p.name.as_str());
            let source = (s.project(host, id).is_some() && has(host)).then(|| Source { host: host.clone(), payload: json!({ "project_id": id }) });
            (name.to_owned(), Vec::from_iter(source), Vec::new())
        }
        Whose::Profile(name) => {
            let (with, without): (Vec<&Profile>, Vec<&Profile>) = own.iter().partition(|p| has(&p.host_id));
            let source = |p: &&Profile| Source { host: p.host_id.clone(), payload: json!({ "profile_id": p.id }) };
            let named = without.iter().map(|p| s.host(&p.host_id).map_or(p.host_id.as_str(), |h| h.name.as_str()));
            (name.clone(), with.iter().map(source).collect(), named.collect::<Vec<_>>())
        }
    };
    let on = is_on(s);
    let body = match whose {
        _ if !on => vec![switched_off()],
        Whose::Project { host, id } => match s.project(host, id) {
            None => vec![ui::prose(if s.board.loaded { "Project not found." } else { "Loading the project…" })],
            Some(p) if sources.is_empty() => {
                let on = s.host(host).map_or("another host", |h| h.name.as_str());
                vec![nothing(ui::prose(format!("{} is on {on}, which hasn't Learning. {WITHOUT}", p.name)))]
            }
            Some(_) => subjects(s, whose, &sources, wide),
        },
        Whose::Profile(name) => {
            let mut all = if sources.is_empty() { Vec::new() } else { subjects(s, whose, &sources, wide) };
            if !without.is_empty() {
                let has = if without.len() == 1 { "hasn't" } else { "haven't" };
                let said = format!("Not shown: {name}'s subjects on {}, which {has} Learning. {WITHOUT}", listed(&without));
                all.push(settings::faint(said).key("without").align(rune::Align::Center));
            }
            all
        }
    };
    let to = whose.clone();
    let back = crumb(&crumb_said, move |s| s.show(to.scope()), &icons::GRADUATION_CAP, "Learn");
    let head = row().shrink().items_center().gap(6.0).child(back).child(help("Learn", ABOUT));
    let new = (on && !sources.is_empty()).then(|| new_button("learn/new", whose, Kind::Primary));
    let body = ui::scroller("learn").items_center().child(col().w(wide).py(24.0).gap(12.0).children(body));
    frame(head, Vec::from_iter(new), body, width)
}

fn new_button(key: &str, whose: &Whose, kind: Kind) -> El {
    let whose = whose.clone();
    let look = Look { icon: Some(&icons::PLUS), ..Look::default() };
    ui::button(key, "New subject", kind, look).on_press(move |s: &mut State, tx: &mut Tx| new::begin(s, &whose, tx))
}

/// What to do for it to be there.
fn switched_off() -> El {
    let to = ui::tap("learn/experiments", "Settings → Experiments")
        .role("link")
        .child(text("Settings → Experiments").font(type_::BODY).color(theme::accent()))
        .on_press(|s: &mut State| s.visit(Page::Settings(settings::Tab::Experiments)));
    let said = |said: &str| text(said.to_owned()).font(type_::BODY).color(theme::muted());
    nothing(row().flex_wrap().justify_center().gap(4.0).child(said("Learning is an experiment. Switch it on in")).child(to))
}

fn subjects(s: &State, whose: &Whose, sources: &[Source], width: f32) -> Vec<El> {
    let (mut all, mut failed, mut asking, mut read) = (Vec::new(), Vec::new(), false, false);
    for of in sources {
        match s.read_as::<Vec<Subject>>(&of.host, "learning.subjects", of.payload.clone(), None) {
            Got::Asking => asking = true,
            Got::Refused(why) => {
                let host = s.host(&of.host).map_or(of.host.as_str(), |h| h.name.as_str());
                let said = if sources.len() > 1 { format!("{host}: {why}") } else { why };
                failed.push(ui::error_text(&said).key(format!("failed/{}", of.host)));
            }
            Got::Is(own) => {
                read = true;
                all.extend((0..own.len()).map(|i| (of.host.as_str(), Rc::clone(&own), i)));
            }
        }
    }
    let list = if !all.is_empty() {
        let lines = all.iter().map(|(host, own, i)| line(s, whose, host, &own[*i], width));
        Some(col().key("subjects").role("list").label("Subjects").w_full().gap(10.0).children(lines))
    } else if read && !asking {
        let more = match whose {
            Whose::Profile(_) => {
                "a part of one of your projects, or anything else, small enough to learn in a few sittings, such as “how a rocket engine's turbopump works”."
            }
            Whose::Project { .. } => "a part of the project to learn in a few sittings, such as “the language” or “how a chart runs”.",
        };
        let said = text(format!("No subjects yet. New subject starts one: {more}")).font(type_::BODY).color(theme::muted());
        let said = said.w_full().wrap().align(rune::Align::Center);
        Some(nothing(col().w_full().items_center().gap(12.0).child(said).child(new_button("learn/first", whose, Kind::Secondary))))
    } else {
        None
    };
    list.into_iter().chain(asking.then(|| ui::spinner(14.0, theme::accent()).key("asking"))).chain(failed).collect()
}

fn line(s: &State, page: &Whose, host: &str, of: &Subject, width: f32) -> El {
    let whose = match &of.project_id {
        Some(id) => Whose::Project { host: host.to_owned(), id: id.clone() },
        None => Whose::Profile(profile_of(&s.board, host, &of.profile_id).unwrap_or_default().to_owned()),
    };
    let task = of.task_id.as_ref().and_then(|id| s.task(&TaskRef { host: host.to_owned(), id: id.clone() }));
    let asks = task.is_some_and(|t| t.status == Status::NeedsAttention);
    let opens = |el: El| {
        let (whose, host, id) = (whose.clone(), host.to_owned(), of.id.clone());
        el.on_press(move |s: &mut State| visit(s, &whose, &host, &id, None))
    };
    let name = ui::tap(format!("subject/{}", of.id), of.name.clone())
        .shrink()
        .hover_brightness(1.2)
        .child(text(of.name.clone()).font(type_::TITLE).color(theme::fg()).shrink().truncate());
    let running = task.is_some_and(|t| t.running).then(|| ui::spinner(12.0, theme::status(Status::InProgress)).key("running").help("Its agent is working"));
    let waits = asks.then(|| pill("A question is waiting", theme::amber()));
    let top = row().w_full().items_center().gap(8.0).child(opens(name)).child(status(of)).children(running).children(waits);
    let project = matches!(page, Whose::Profile(_)).then(|| {
        let of = of.project_id.as_ref().map_or(Some("No project"), |id| s.project(host, id).map(|p| p.name.as_str()));
        small(of.unwrap_or("A project that isn't there"), theme::faint()).key("project")
    });
    let scope = (!of.scope.is_empty())
        .then(|| text(of.scope.clone()).key("scope").font(TextStyle::new(12.5, 400.0).lh(18.0)).color(theme::muted()).w_full().max_lines(2).mt(4.0));
    let title = if of.is_known() { "Open" } else { "Continue" };
    let go = ui::button(format!("subject/{}/open", of.id), title, if asks { Kind::Primary } else { Kind::Secondary }, Look::default());
    let words = col().w(0.0).grow(1.0).child(top).children(project).children(scope);
    col()
        .key(format!("line/{}", of.id))
        .role("listitem")
        .label(of.name.clone())
        .w_full()
        .padding(16.0)
        .radius(12.0)
        .border(1.0, theme::line())
        .fill(theme::panel())
        .child(row().w_full().items_start().gap(12.0).child(words).child(opens(go)))
        .child(bar(of.levels, width - 34.0).mt(12.0))
        .child(row().key("facts").w_full().flex_wrap().items_center().gap(16.0).mt(8.0).children(facts(s, &whose, host, of)))
}

/// What the pages of a subject have to do between one drawing and the next.
pub fn follow(s: &mut State, now: i64, tx: &mut Tx) -> bool {
    subject::follow(s, tx) | editor::follow(s, now, tx) | server::follow(s, now, tx)
}
