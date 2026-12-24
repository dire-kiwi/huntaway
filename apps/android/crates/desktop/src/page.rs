//! What fills the window beside the sidebar: a board, an assistant's thread or, in the threads workspace, the open task
//! (apps/web/src/App.tsx, components/task/{AssistantPage,ProjectAssistantPage,AssistantHostPicker}.tsx).

use huntaway_client::logic::details::Facts;
use huntaway_client::logic::kanban::Scope;
use huntaway_client::logic::sidebar::{Away, Home, assistant, assistant_home, host_has, profile_of, project_assistant};
use huntaway_client::model::{Project, Task};
use rune::{El, col, row, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::action::{self, Action};
use crate::learn::{self, Whose};
use crate::state::{State, TaskRef};
use crate::theme;
use crate::{form, icons, inbox, plugins, project, settings, ui};

/// What a host needs for a project's assistant.
pub const PROJECT_ASSISTANTS: &str = "project_assistants";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    /// The board of the scope that is shown, or its threads.
    #[default]
    Board,
    /// The assistant of the profile of this name.
    Assistant(String),
    ProjectAssistant {
        host: String,
        id: String,
    },
    /// A page that a plugin of the board has.
    Plugin {
        id: String,
        path: String,
    },
    Settings(settings::Tab),
    /// What was done, by the profile of this name or by all.
    Analytics(Option<String>),
    /// A page of the guide, by its id.
    Guide(String),
    /// What one host is set to, by its id.
    Host(String),
    /// What a project is set to.
    Project {
        host: String,
        id: String,
        tab: project::Tab,
    },
    /// The images that a project's tasks generated.
    Gallery {
        host: String,
        id: String,
    },
    /// What there is to learn.
    Learn(Whose),
    /// A subject by its host and id: its thread, or a page of its guide.
    Subject {
        whose: Whose,
        host: String,
        id: String,
        guide: Option<String>,
    },
}

/// Where a profile was left.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub page: Page,
    pub scope: Option<Scope>,
}

/// How the open task stands in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stands {
    /// It is the page: nothing is behind it, and it isn't closed.
    Whole,
    Beside,
    Over,
}

#[derive(Default)]
pub struct Ui {
    /// The page whose assistant was asked for, and why there is none.
    asked: Option<Page>,
    error: Option<String>,
    pub moving: Action,
}

fn is_assistant(t: &Task) -> bool {
    Facts::of(t).assistant
}

impl State {
    pub fn stands(&self) -> Option<Stands> {
        let open = self.open.as_ref()?;
        let whole = match &self.page {
            Page::Board => self.prefs.threads || self.setup_thread().as_ref() == Some(open),
            Page::Subject { host, id, .. } => self.task(open).is_some_and(|t| t.host_id == *host && t.learning_subject_id.as_ref() == Some(id)),
            _ => self.task(open).is_some_and(|t| is_assistant(t)),
        };
        Some(match () {
            () if whole => Stands::Whole,
            () if self.beside && self.page == Page::Board => Stands::Beside,
            () => Stands::Over,
        })
    }

    /// The task covers what it was opened from.
    pub fn covers(&self) -> bool {
        self.stands() == Some(Stands::Over)
    }

    /// Goes to `page`, with the task that filled the last one closed.
    pub fn visit(&mut self, page: Page) {
        if page != Page::Board || self.stands() == Some(Stands::Whole) {
            self.shut_task();
        }
        match &page {
            Page::Board | Page::Plugin { .. } | Page::Settings(_) | Page::Host(_) | Page::Analytics(_) | Page::Guide(_) => {}
            Page::Assistant(name) => self.picked = Some(Scope::Profile(name.clone())),
            Page::Learn(whose) | Page::Subject { whose, .. } => self.picked = Some(whose.scope()),
            Page::ProjectAssistant { host, id } | Page::Project { host, id, .. } | Page::Gallery { host, id } => {
                self.picked = Some(Scope::Project { host: host.clone(), id: id.clone() })
            }
        }
        self.page = page;
        project::left(self);
        self.gallery = crate::gallery::Ui::default();
        self.paging = Ui::default();
        self.over = None;
        self.kanban.left();
        self.keep_place();
    }

    /// Shows a board, or the threads there.
    pub fn show(&mut self, scope: Scope) {
        self.picked = Some(scope);
        self.visit(Page::Board);
    }

    pub fn keep_place(&mut self) {
        let Some(name) = self.profile().map(str::to_owned) else { return };
        let place = Place { page: self.page.clone(), scope: self.scope() };
        if self.prefs.profile.as_ref() != Some(&name) || self.prefs.places.get(&name) != Some(&place) {
            self.prefer(|p| {
                p.places.insert(name.clone(), place);
                p.profile = Some(name);
            });
        }
    }

    /// Shows the profile called `name` as it was left; the one that is shown goes to its board.
    pub fn switch(&mut self, name: &str) {
        let left = self.prefs.places.get(name).filter(|_| self.profile() != Some(name)).cloned();
        match left {
            Some(Place { page, scope: Some(scope) }) if self.is_there(&scope) => {
                self.picked = Some(scope);
                self.visit(page);
            }
            _ => self.show(Scope::Profile(name.to_owned())),
        }
        // A place that has moved to another profile since isn't one of this one's.
        if self.profile() != Some(name) {
            self.show(Scope::Profile(name.to_owned()));
        }
    }

    pub fn is_there(&self, scope: &Scope) -> bool {
        match scope {
            Scope::Project { host, id } => self.project(host, id).is_some(),
            Scope::Group { .. } => !scope.tasks(&self.board).is_empty() || self.group_has_projects(scope),
            Scope::Profile(name) => self.board.profiles.iter().any(|p| p.name == *name),
        }
    }

    fn group_has_projects(&self, scope: &Scope) -> bool {
        let Scope::Group { host, name } = scope else { return false };
        !huntaway_client::logic::sidebar::group_projects(&self.board, host, name).is_empty()
    }

    pub fn project(&self, host: &str, id: &str) -> Option<&Project> {
        self.board.projects.iter().find(|p| p.host_id == host && p.id == id)
    }

    /// Where `t` is shown when it is an assistant's or teaches a subject.
    pub fn page_of(&self, t: &Task) -> Option<Page> {
        if t.learning_subject_id.is_some() {
            return learn::page_of(self, t);
        }
        if !is_assistant(t) {
            return None;
        }
        Some(match &t.assistant_project_id {
            Some(id) => Page::ProjectAssistant { host: t.host_id.clone(), id: id.clone() },
            None => Page::Assistant(profile_of(&self.board, &t.host_id, &t.profile_id)?.to_owned()),
        })
    }
}

/// The thread of the page's assistant, and the call that makes it.
fn thread_of(s: &State) -> (Option<TaskRef>, Option<(String, Value)>) {
    match &s.page {
        Page::Subject { host, id, .. } => (learn::thread_of(s, host, id).filter(|_| learn::is_on(s)), None),
        Page::Assistant(name) => {
            let Some(home) = assistant_home(&s.board, name) else { return (None, None) };
            let makes = home.profile.as_ref().ok().map(|id| (home.host.clone(), json!({ "profile_id": id, "here": true })));
            (assistant(&s.board, &home).map(|t| TaskRef::of(t)), makes)
        }
        Page::ProjectAssistant { host, id } => {
            let of = s.project(host, id).filter(|_| s.host(host).is_some_and(|h| host_has(h, PROJECT_ASSISTANTS)));
            let makes = of.map(|p| (host.clone(), json!({ "profile_id": p.profile_id, "project_id": p.id })));
            (project_assistant(&s.board, host, id).map(|t| TaskRef::of(t)), makes)
        }
        _ => (None, None),
    }
}

/// Opens the thread that is to fill the page, once there is one. One that isn't there yet is made.
pub fn follow(s: &mut State) -> bool {
    if !s.board.loaded || s.open.is_some() {
        return false;
    }
    if s.page == Page::Board {
        return inbox::follow(s);
    }
    if matches!(s.page, Page::Plugin { .. }) {
        return plugins::follow(s);
    }
    let (there, makes) = thread_of(s);
    if let Some(t) = there {
        if s.over.is_none() && s.top.is_empty() {
            s.open_task(t);
            return true;
        }
        return false;
    }
    let (Some((host, payload)), Some(client)) = (makes, s.client.clone()) else { return false };
    if s.paging.asked.as_ref() == Some(&s.page) {
        return false;
    }
    let page = s.page.clone();
    s.paging = Ui { asked: Some(page.clone()), ..Ui::default() };
    // The board says of the thread it makes.
    s.when(client.call(&host, "assistant.get", payload), move |s, answer, _| {
        if s.page == page {
            s.paging.error = answer.err().map(|why| why.text);
        }
    });
    false
}

/// Why the assistant of the profile called `name` isn't there.
pub fn unavailable(s: &State, name: &str, home: &Home) -> String {
    let host = s.host(&home.host).map_or("its host", |h| &h.name);
    if home.profile == Err(Away::Offline) {
        return format!("{name}'s assistant runs on {host}, which is offline. It's there again once the host reconnects.");
    }
    format!("{name}'s assistant runs on {host}, which has no {name} profile yet. Add one there in Settings → Profiles.")
}

fn said(s: &State) -> String {
    let opening = "Opening the assistant…".to_owned();
    let error = s.paging.error.as_ref();
    match &s.page {
        Page::Assistant(_) | Page::ProjectAssistant { .. } if !s.board.loaded => opening,
        Page::Assistant(name) => match (error, assistant_home(&s.board, name)) {
            (Some(why), _) => format!("Couldn't open {name}'s assistant: {why}"),
            (_, None) => format!("{name} has no assistant: its host is offline."),
            (_, Some(home)) => {
                if home.profile.is_ok() {
                    opening
                } else {
                    unavailable(s, name, &home)
                }
            }
        },
        Page::ProjectAssistant { host, id } => {
            let Some(p) = s.project(host, id) else { return "Project not found.".into() };
            match error {
                Some(why) => format!("Couldn't open {}'s assistant: {why}", p.name),
                None if !s.host(host).is_some_and(|h| host_has(h, PROJECT_ASSISTANTS)) => {
                    format!("{}'s host runs an older Huntaway, which has no project assistants. It has once it's updated.", p.name)
                }
                None => opening,
            }
        }
        _ => String::new(),
    }
}

/// The page of an assistant while its thread isn't there, or is behind another task.
pub fn view(s: &State, width: f32) -> El {
    let picker = if let Page::Assistant(name) = &s.page { host_picker(s, name) } else { None };
    let words = text(said(s)).role("status").font(theme::type_::BODY).color(theme::muted()).max_w(460.0).wrap().align(rune::Align::Center);
    col()
        .key("page")
        .w(width)
        .h_full()
        .fill(theme::bg())
        .child(row().key("bar").w_full().h(48.0).px(12.0).items_center().justify_end().children(picker))
        .child(col().w_full().grow(1.0).center().padding(24.0).child(words))
}

/// On which computer a profile's assistant runs, where there are several.
pub fn host_picker(s: &State, name: &str) -> Option<El> {
    let local = s.board.hosts.iter().find(|h| h.local)?;
    let own = s.board.profiles.iter().find(|p| p.host_id == local.id && p.name == name)?;
    let picked = own.assistant_host.clone().unwrap_or_default();
    let mut lines = vec![(String::new(), format!("This host ({})", local.name))];
    lines.extend(s.board.hosts.iter().filter(|h| !h.local && h.connected).map(|h| (h.id.clone(), h.name.clone())));
    if lines.len() == 1 && picked.is_empty() {
        return None;
    }
    if !lines.iter().any(|(id, _)| *id == picked) {
        lines.push((picked.clone(), s.host(&picked).map_or_else(|| "A host that's gone".to_owned(), |h| format!("{} (offline)", h.name))));
    }
    let (host, id) = (own.host_id.clone(), own.id.clone());
    let label = format!("Where {name}'s assistant runs");
    let select = form::select("assistant/host", &label, lines, &picked, move |s, to| {
        let to = if to.is_empty() { Value::Null } else { to.into() };
        let payload = json!({ "id": id, "patch": { "assistant_host": to } });
        action::run(
            s,
            &host,
            "profiles.update",
            payload,
            |s| &mut s.paging.moving,
            move |s, answer, _| {
                if answer.is_none() {
                    let why = s.paging.moving.error.take().unwrap_or_default();
                    s.say(format!("Couldn't move the assistant: {why}"));
                }
            },
        );
    });
    let select = select.h(26.0).w(150.0).disabled(s.paging.moving.busy());
    Some(row().key("assistant/where").items_center().gap(4.0).help(label).child(ui::icon(&icons::SERVER, 12.0, theme::faint())).child(select))
}
