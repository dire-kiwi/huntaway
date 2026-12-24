//! What a project is set to, by its tabs: what is changed in any of them is saved together
//! (apps/web/src/components/settings/project/ProjectSettings.tsx).

mod automations;
mod prompts;
mod tabs;
mod tools;
pub mod workflows;

use std::collections::{BTreeMap, HashMap};

use huntaway_client::model::{Profile, Project, Reviewer};
use rune::{El, Icon, TextEdit, Tx, col, edit_access_opt, row, spacer, text};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::action::{self, Action};
use crate::composer::growing;
use crate::confirm::{self, Confirm};
use crate::form::{self, MONO, Named};
use crate::icons;
use crate::page::Page;
use crate::reviewers::List;
use crate::settings::{self, Heading, Shell, faint, field, switched};
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};

pub use tools::Ui as Tools;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    #[default]
    General,
    Agents,
    Tools,
    Worktrees,
    Prompts,
    Review,
    PullRequests,
    Workflows,
    Automations,
    Scripts,
}

/// The tabs, those that belong together in one list.
const GROUPS: &[&[Tab]] = &[
    &[Tab::General],
    &[Tab::Agents, Tab::Tools],
    &[Tab::Worktrees, Tab::Prompts, Tab::Review, Tab::PullRequests],
    &[Tab::Workflows, Tab::Automations, Tab::Scripts],
];

struct About {
    id: &'static str,
    label: &'static str,
    glyph: &'static Icon,
    said: &'static str,
    help: Option<&'static str>,
    /// What of a project it changes.
    fields: &'static [&'static str],
}

impl Tab {
    fn about(self) -> About {
        let of = |id, label, glyph, said, fields| About { id, label, glyph, said, help: None, fields };
        match self {
            Self::General => {
                of("general", "General", &icons::SLIDERS_HORIZONTAL, "The project's name, key and folder.", &["name", "key", "repo_path", "group_name"])
            }
            Self::Agents => of(
                "agents",
                "Agents",
                &icons::BOT,
                "How the project's agents run. What's left unset follows the profile or the host.",
                &["model", "output_style", "claude_config_ids", "github_account", "permission_mode", "unlimited_agent_messages"],
            ),
            Self::Tools => of("tools", "Skills and MCP", &icons::PUZZLE, "The skills and MCP servers the project's agents get. Saved as you change them.", &[]),
            Self::Worktrees => of(
                "worktrees",
                "Worktrees",
                &icons::GIT_BRANCH,
                "Where tasks do their work, and how a task's worktree is set up and removed.",
                &["base_branch", "use_worktrees", "worktrees_root", "copy_files", "link_folders", "setup_script", "teardown_script"],
            ),
            Self::Prompts => About {
                help: Some("Each is the host's default until the project has its own. Agents can change them too, when you ask them."),
                ..of("prompts", "Prompts", &icons::MESSAGE_SQUARE_TEXT, "What the board tells agents as a task moves across it.", &prompts::FIELDS)
            },
            Self::Review => of(
                "review",
                "Review",
                &icons::SCAN_SEARCH,
                "Agents that review and summarise each task's changes.",
                &["auto_review", "review_rounds", "reviewers", "auto_summary", "summarizers"],
            ),
            Self::PullRequests => of(
                "pull-requests",
                "Pull requests",
                &icons::GIT_PULL_REQUEST,
                "Each task's pull request, and when it's merged.",
                &["pull_requests", "watch_pull_requests", "pr_preview_url", "require_pr_approval", "merge_approval", "done_when_merged"],
            ),
            Self::Workflows => About {
                help: Some(
                    "Each column step is a column: a task entering it has its agent sent the column's prompt, and once that work is done the steps after it run (checks, agents that review or report in tabs of the task, pull requests, messages to the task's agent, and the next column).\nBoard's default is what the board does without workflows, as one to change.",
                ),
                ..of("workflows", "Workflows", &icons::WORKFLOW, "A task's way across the board, drawn as steps. Saved as you change them.", &[])
            },
            Self::Automations => {
                of("automations", "Automations", &icons::ZAP, "Create a task, or message one, on a schedule or from a webhook. Saved as you change them.", &[])
            }
            Self::Scripts => About {
                help: Some(
                    "They run in the task's worktree (or the repository without one), e.g. to send a notification or clean up a finished build. Output shows in the task's thread.\nVariables: $IA_OLD_STATUS, $IA_NEW_STATUS (e.g. in_review), $IA_TASK_KEY, $IA_TASK_TITLE, $IA_RESOLUTION, $IA_PR_URL and the setup script's.",
                ),
                ..of(
                    "scripts",
                    "Status scripts",
                    &icons::SQUARE_TERMINAL,
                    "Run with bash when a task moves to another column.",
                    &["status_script", "status_scripts"],
                )
            },
        }
    }
}

/// A field that is written, and what the project had when that began.
struct Text {
    edit: TextEdit,
    was: String,
}

/// What of a project is changed and not saved.
#[derive(Default)]
pub struct Ui {
    /// The project it is of, by its host and id.
    of: Option<(String, String)>,
    /// A script of a column is `status_scripts/` and its status.
    texts: HashMap<String, Text>,
    values: BTreeMap<&'static str, Value>,
    named: HashMap<&'static str, Named>,
    /// Its own of what is the profile's while it is none.
    configs: Option<Option<Vec<String>>>,
    reviewers: Option<Option<List>>,
    summarizers: Option<Option<List>>,
    /// The folder is to go where its path says.
    move_repo: bool,
    saving: Action,
    saved: bool,
    prompt: prompts::Ui,
    merged: Option<Vec<tabs::Merged>>,
    pub tools: Tools,
}

const SCRIPTS: &str = "status_scripts/";

/// An empty text is as none.
fn same(a: &Value, b: &Value) -> bool {
    let is_none = |v: &Value| v.is_null() || v.as_str() == Some("");
    a == b || is_none(a) && is_none(b)
}

fn or_none(said: &str) -> Value {
    if said.is_empty() { Value::Null } else { said.into() }
}

impl Ui {
    /// All that was changed, as it is sent. `defaults` has the host's prompts.
    fn edits(&self, p: &Project, defaults: Option<&Value>) -> Map<String, Value> {
        let mut all = Map::new();
        let mut scripts = p.status_scripts.clone();
        for (key, text) in self.texts.iter().filter(|(_, t)| t.edit.text != t.was) {
            let (said, trimmed) = (text.edit.text.as_str(), text.edit.text.trim());
            if let Some(status) = key.strip_prefix(SCRIPTS) {
                scripts.insert(status.to_owned(), said.to_owned());
                all.insert("status_scripts".into(), json!(scripts));
                continue;
            }
            let to = match key.as_str() {
                "base_branch" | "model" => or_none(said),
                "pr_preview_url" => or_none(trimmed),
                "repo_path" => trimmed.into(),
                "review_rounds" => trimmed.parse::<f64>().map_or(0, |n| n.clamp(0.0, 20.0) as u32).into(),
                key if prompts::FIELDS.contains(&key) && defaults.is_some_and(|d| d[key] == *said) => Value::Null,
                _ => said.into(),
            };
            all.insert(key.clone(), to);
        }
        all.extend(self.values.iter().map(|(key, to)| ((*key).to_owned(), to.clone())));
        all.extend(self.named.iter().map(|(key, to)| ((*key).to_owned(), or_none(to.said()))));
        if let Some(own) = &self.configs {
            all.insert("claude_config_ids".into(), own.as_ref().filter(|ids| !ids.is_empty()).map_or(Value::Null, |ids| json!(ids)));
        }
        for (key, own) in [("reviewers", &self.reviewers), ("summarizers", &self.summarizers)] {
            if let Some(own) = own {
                all.insert(key.into(), json!(own.as_ref().map(List::value).unwrap_or_default()));
            }
        }
        all
    }

    /// Those of [`Self::edits`] that the project doesn't have.
    fn patch(&self, p: &Project, defaults: Option<&Value>) -> Map<String, Value> {
        let own = json!(p);
        let list = |of: &[Reviewer], sums| json!(if of.is_empty() { Vec::new() } else { List::of(sums, of).value() });
        let is_new = |key: &str, to: &Value| match key {
            "reviewers" => *to != list(&p.reviewers, false),
            "summarizers" => *to != list(&p.summarizers, true),
            // A column without a script is as one whose script is empty.
            "status_scripts" => {
                let of = |v: &Value| {
                    v.as_object().into_iter().flatten().filter(|(_, s)| s.as_str() != Some("")).map(|(k, v)| (k.clone(), v.clone())).collect::<Map<_, _>>()
                };
                of(to) != of(&own[key])
            }
            _ => !same(to, &own[key]),
        };
        let mut all: Map<String, Value> = self.edits(p, defaults).into_iter().filter(|(key, to)| is_new(key, to)).collect();
        if self.move_repo && all.contains_key("repo_path") {
            all.insert("move_repo".into(), true.into());
        }
        all
    }

    /// Forgets what was written of `key`.
    fn drop(&mut self, key: &str) {
        self.texts.retain(|k, _| k != key && !(key == "status_scripts" && k.starts_with(SCRIPTS)));
        self.values.remove(key);
        self.named.remove(key);
        match key {
            "claude_config_ids" => self.configs = None,
            "reviewers" => self.reviewers = None,
            "summarizers" => self.summarizers = None,
            "repo_path" => self.move_repo = false,
            _ => {}
        }
    }
}

fn shown(s: &State) -> Option<&Project> {
    let Page::Project { host, id, .. } = &s.page else { return None };
    s.project(host, id)
}

fn defaults(s: &State, host: &str) -> Option<Value> {
    s.read(host, prompts::DEFAULTS, Value::Null, None).value().cloned()
}

/// What the project has of a field that is written.
fn own_text(s: &State, p: &Project, key: &str) -> String {
    if let Some(status) = key.strip_prefix(SCRIPTS) {
        return p.status_scripts.get(status).cloned().unwrap_or_default();
    }
    match &json!(p)[key] {
        Value::String(said) => said.clone(),
        Value::Null if prompts::FIELDS.contains(&key) => defaults(s, &p.host_id).and_then(|d| d[key].as_str().map(str::to_owned)).unwrap_or_default(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The field of `key` as it is written: it follows the project until it is changed.
fn edit_of<'a>(s: &'a mut State, key: &str) -> Option<&'a mut TextEdit> {
    let own = own_text(s, shown(s)?, key);
    let ui = &mut s.project_page;
    ui.saved = false;
    let text = ui.texts.entry(key.to_owned()).or_insert_with(|| Text { edit: TextEdit::new(&own), was: own.clone() });
    if text.edit.text == text.was && text.was != own {
        *text = Text { edit: TextEdit::new(&own), was: own };
    }
    Some(&mut text.edit)
}

fn set(s: &mut State, key: &'static str, to: Value) {
    s.project_page.values.insert(key, to);
    s.project_page.saved = false;
}

/// The project that is shown with its settings, and what a tab draws of them.
struct View<'a> {
    s: &'a State,
    p: &'a Project,
    profile: Option<&'a Profile>,
    own: Value,
}

impl View<'_> {
    fn ui(&self) -> &Ui {
        &self.s.project_page
    }

    /// What a field shows.
    fn edit(&self, key: &str) -> TextEdit {
        let own = || own_text(self.s, self.p, key);
        match self.ui().texts.get(key) {
            Some(text) if text.edit.text != text.was => text.edit.clone(),
            Some(text) if text.was == own() => text.edit.clone(),
            _ => TextEdit::new(own()),
        }
    }

    fn value(&self, key: &str) -> &Value {
        self.ui().values.get(key).unwrap_or(&self.own[key])
    }

    fn is_on(&self, key: &str) -> bool {
        self.value(key).as_bool().unwrap_or_default()
    }

    fn line(&self, key: &'static str, label: &str, hint: &str) -> El {
        form::input(format!("project/{key}"), label, hint, &self.edit(key)).on_edit_opt(edit_access_opt(move |s: &mut State| edit_of(s, key)))
    }

    fn path(&self, key: &'static str, label: &str, hint: &str) -> El {
        self.line(key, label, hint).font(MONO)
    }

    /// Something of several lines.
    fn area(&self, key: &str, label: &str, hint: &str, least: f32) -> El {
        let of = key.to_owned();
        let edit = ui::input(format!("project/{key}"), label, hint, &self.edit(key)).min_h(least);
        growing(edit.on_edit_opt(edit_access_opt(move |s: &mut State| edit_of(s, &of))), 8.0, 420.0).w_full()
    }

    fn script(&self, key: &str, label: &str, hint: &str, least: f32) -> El {
        let of = key.to_owned();
        let edit = ui::input(format!("project/{key}"), label, hint, &self.edit(key)).font(MONO).min_h(least);
        growing(edit.on_edit_opt(edit_access_opt(move |s: &mut State| edit_of(s, &of))), 8.0, 420.0).w_full()
    }

    fn toggle(&self, key: &'static str, label: &str, said: &'static str) -> El {
        let on = self.is_on(key);
        switched(&format!("project/{key}"), label, on, said, move |s| set(s, key, (!on).into()))
    }

    /// One of the project's own, or the profile's while nothing is picked.
    fn inherits(&self, key: &'static str, label: &str, said: &'static str, profiles: bool, [on, off]: [&str; 2]) -> El {
        let of = if profiles { on } else { off };
        let lines =
            vec![(String::new(), format!("The profile's setting ({})", of.to_lowercase())), ("on".into(), on.to_owned()), ("off".into(), off.to_owned())];
        let now = self.value(key).as_bool().map_or("", |is| if is { "on" } else { "off" });
        let select =
            form::select(&format!("project/{key}"), label, lines, now, move |s, id| set(s, key, if id.is_empty() { Value::Null } else { (id == "on").into() }));
        field(label, said, select.w_full())
    }
}

fn save(s: &mut State) {
    let Some(p) = shown(s) else { return };
    let (host, id) = (p.host_id.clone(), p.id.clone());
    let patch = s.project_page.patch(p, defaults(s, &host).as_ref());
    if patch.is_empty() {
        return;
    }
    let of = s.project_page.of.clone();
    let payload = json!({ "id": id, "patch": patch });
    action::run(
        s,
        &host,
        "projects.update",
        payload,
        |s| &mut s.project_page.saving,
        move |s, answer, _| {
            let Some(made) = answer.filter(|_| s.project_page.of == of) else { return };
            // The project as it is now: the board may only say so later.
            let Some(p) = shown(s) else { return };
            let had = serde_json::from_value::<Project>(made).map_or_else(|_| p.clone(), |made| Project { host_id: p.host_id.clone(), ..made });
            let now = s.project_page.edits(&had, defaults(s, &had.host_id).as_ref());
            for (key, sent) in &patch {
                // What was written since is still to be saved.
                if now.get(key).is_none_or(|now| now == sent) {
                    s.project_page.drop(key);
                }
            }
            s.project_page.saved = true;
        },
    );
}

fn discard(s: &mut State) {
    let ui = &mut s.project_page;
    let (of, tools, prompt) = (ui.of.take(), std::mem::take(&mut ui.tools), std::mem::take(&mut ui.prompt));
    *ui = Ui { of, tools, prompt, ..Ui::default() };
}

impl State {
    /// Shows what a project is set to.
    pub fn set_up_project(&mut self, host: &str, id: &str) {
        self.visit(Page::Project { host: host.to_owned(), id: id.to_owned(), tab: Tab::default() });
    }
}

/// What is written of a project goes with its page.
pub fn left(s: &mut State) {
    let of = if let Page::Project { host, id, .. } = &s.page { Some((host.clone(), id.clone())) } else { None };
    if s.project_page.of != of {
        s.project_page = Ui { of, ..Ui::default() };
    }
}

fn remove(s: &mut State, p: &Project) {
    let asked = Confirm {
        title: format!("Delete {}", p.name),
        body: "This deletes the project, its tasks and their threads, and removes their worktrees. Task branches stay in the repository.".into(),
        does: "Delete project",
        host: p.host_id.clone(),
        method: "projects.delete",
        payload: json!({ "id": p.id }),
        then: Box::new(|s, _| {
            s.picked = None;
            s.visit(Page::Board);
        }),
    };
    confirm::ask(s, asked);
}

fn footer(s: &State, unsaved: &[&str]) -> El {
    let ui = &s.project_page;
    let busy = ui.saving.busy();
    let go = ui::button("project/save", "Save changes", Kind::Primary, Look { busy, disabled: unsaved.is_empty(), icon: None }).on_press(save);
    let drop =
        (!unsaved.is_empty()).then(|| ui::button("project/discard", "Discard", Kind::Ghost, Look { disabled: busy, ..Look::default() }).on_press(discard));
    let small = |said: String| text(said).key("said").role("status").font(type_::SMALL).color(theme::muted()).w(0.0).grow(1.0).truncate();
    let said = match &ui.saving.error {
        Some(why) => ui::error_text(why).key("why").w(0.0).grow(1.0),
        None if !unsaved.is_empty() => small(format!("Unsaved changes in {}", unsaved.join(", "))),
        None => small(if ui.saved { "Saved".into() } else { String::new() }),
    };
    row().w_full().items_center().gap(8.0).px(20.0).py(10.0).child(go).children(drop).child(said)
}

pub fn view(s: &State, host: &str, id: &str, tab: Tab, width: f32) -> El {
    let Some(p) = s.project(host, id) else {
        return col().w(width).h_full().fill(theme::bg()).padding(24.0).child(ui::prose("Project not found."));
    };
    let patch = s.project_page.patch(p, defaults(s, host).as_ref());
    let profile = s.board.profiles.iter().find(|x| x.host_id == p.host_id && x.id == p.profile_id);
    let is_unsaved = |t: &Tab| t.about().fields.iter().any(|f| patch.contains_key(*f));
    let line = |of: &Tab| {
        let (of, a) = (*of, of.about());
        let to = Page::Project { host: host.to_owned(), id: id.to_owned(), tab: of };
        let mark = is_unsaved(&of).then(|| ui::dot(6.0, theme::accent()).key("unsaved").help("Has changes that aren't saved"));
        settings::tab(format!("project/tab/{}", a.id), a.label, a.glyph, of == tab).children(mark).on_press(move |s: &mut State| s.visit(to.clone()))
    };
    let tabs = GROUPS.iter().map(|g| g.iter().map(line).collect()).collect();
    let (to, of) = (host.to_owned(), id.to_owned());
    let title = row()
        .items_center()
        .gap(8.0)
        .child(
            ui::tap("project/board", format!("Back to {}", p.name))
                .child(text(p.name.clone()).font(type_::NAV).color(theme::muted()))
                .on_press(move |s: &mut State| crate::projects::show(s, &to, &of)),
        )
        .child(text("/").font(type_::NAV).color(theme::faint()))
        .child(text("Settings").role("heading").font(type_::TITLE).color(theme::fg()));
    let v = View { s, p, profile, own: json!(p) };
    let body = match tab {
        Tab::General => v.general(patch.contains_key("repo_path")),
        Tab::Agents => v.agents(),
        Tab::Tools => tools::view(s, p),
        Tab::Worktrees => v.worktrees(),
        Tab::Prompts => v.prompts(),
        Tab::Review => v.review(),
        Tab::PullRequests => v.pull_requests(),
        Tab::Workflows => workflows::view(s, p, profile),
        Tab::Automations => automations::view(s, p),
        Tab::Scripts => v.scripts(),
    };
    let about = tab.about();
    let unsaved: Vec<&str> = GROUPS.iter().copied().flatten().filter(|t| is_unsaved(t)).map(|t| t.about().label).collect();
    let foot = (!about.fields.is_empty() || !unsaved.is_empty()).then(|| footer(s, &unsaved));
    let heading = Heading { title: about.label, about: about.said.into(), help: about.help, right: Vec::new() };
    let body = settings::panel(heading, body).key(about.id);
    Shell { key: "project-page", title, label: "Project settings", tabs, body, foot }.view(width)
}

/// The button that a page of a project has for these.
pub fn opener(host: &str, id: &str) -> El {
    let (host, id) = (host.to_owned(), id.to_owned());
    ui::icon_button("project/settings", "Project settings", &icons::SETTINGS_2, 28.0).on_press(move |s: &mut State, _: &mut Tx| s.set_up_project(&host, &id))
}

/// Something to know that isn't of one field.
fn notice(key: &str, said: String, more: El) -> El {
    row().key(key.to_owned()).w_full().items_start().gap(6.0).padding(10.0).radius(8.0).fill(theme::panel2()).child(faint(said).w(0.0).grow(1.0)).child(more)
}

/// A line with what can be done to its right.
fn beside(said: El, right: El) -> El {
    row().w_full().items_center().gap(12.0).child(said.w(0.0).grow(1.0)).child(spacer().key("space").w(0.0).grow(0.0)).child(right)
}

/// Writes a field, as whoever is at the keyboard would.
pub fn write(s: &mut State, key: &str, said: &str) {
    if let Some(edit) = edit_of(s, key) {
        *edit = TextEdit::new(said);
    }
}

/// Puts the project in another group, unsaved.
pub fn regroup(s: &mut State, to: Named) {
    s.project_page.named.insert("group_name", to);
}
