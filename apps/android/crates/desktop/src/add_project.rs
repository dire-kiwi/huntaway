//! Adds a project: a folder of a host, or a repository that is cloned from GitHub
//! (apps/web/src/components/settings/NewProjectModal.tsx).

mod folder;
mod repo;

use huntaway_client::logic::board::profile_names;
use huntaway_client::logic::kanban::Scope;
use huntaway_client::logic::profiles::clone_dir;
use huntaway_client::logic::repos::{clone_path, last_part};
use huntaway_client::logic::sidebar::{default_agent_host, holds_projects};
use huntaway_client::model::{Config, Host, Profile, Project};
use rune::{El, TextEdit, Tx, col, row, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::form::{self, MONO};
use crate::projects;
use crate::settings::{self, Dialog, Sheet, act, configs, field};
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};

/// Where a project comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    Folder,
    Github,
}

/// A repository that was made on GitHub and that nothing could be pushed to.
struct Unpushed {
    host: String,
    id: String,
    repo: String,
    path: String,
    why: String,
}

#[derive(Default)]
pub struct Ui {
    /// Which opening of the dialog this is: one that was closed says nothing more.
    turn: u64,
    host: String,
    profile: String,
    /// The logins and the directory of a profile that the host doesn't have yet.
    configs: Vec<String>,
    dir: TextEdit,
    name: TextEdit,
    key: TextEdit,
    folder: folder::Ui,
    repo: repo::Ui,
    /// The folder gets a repository on GitHub.
    creates: bool,
    public: bool,
    owner: TextEdit,
    called: TextEdit,
    unpushed: Option<Unpushed>,
}

/// Opens the dialog, for a project of the profile that is shown.
pub fn begin(s: &mut State) {
    let host = default_agent_host(&s.board.hosts).map(|h| h.id.clone()).unwrap_or_default();
    let profile = s.profile().map(str::to_owned).unwrap_or_default();
    s.adding = Ui { turn: s.adding.turn + 1, host, profile, dir: TextEdit::new("~/.claude"), ..Ui::default() };
    s.reread(&["host.listDirs", "profiles.githubRepos"]);
    settings::open(s, Dialog::AddProject);
}

fn act_key(s: &State) -> String {
    format!("add/{}", s.adding.turn)
}

/// What was refused is about something else now.
fn hush(s: &mut State) {
    let key = act_key(s);
    if let Some(it) = s.settings.acts.get_mut(&key) {
        it.error = None;
    }
}

impl Ui {
    fn owner<'a>(&self, s: &'a State) -> Option<&'a Profile> {
        s.board.profiles.iter().find(|p| p.host_id == self.host && p.name == self.profile)
    }

    /// The account that the host's gh is used as.
    fn account(&self, s: &State) -> Option<String> {
        self.owner(s).and_then(|p| p.github_account.clone()).filter(|a| !a.is_empty())
    }

    fn logins<'a>(&'a self, s: &'a State) -> impl Iterator<Item = &'a Config> {
        s.board.configs.iter().filter(|c| c.host_id == self.host)
    }

    fn picked(&self, s: &State) -> Vec<String> {
        self.configs.iter().filter(|id| self.logins(s).any(|c| c.id == **id)).cloned().collect()
    }

    /// Where the profile's repositories go.
    fn clones(&self, s: &State) -> String {
        let own = self.owner(s).and_then(|p| p.clone_dir.as_deref()).map(str::trim).filter(|d| !d.is_empty());
        own.map_or_else(|| clone_dir(&self.profile), str::to_owned)
    }

    /// Where the picked repository is cloned to.
    fn clone_to(&self, s: &State) -> String {
        match (&self.repo.picked, &self.repo.to) {
            (None, _) => String::new(),
            (_, Some(to)) => to.text.clone(),
            (Some(r), None) => clone_path(&self.clones(s), &r.name),
        }
    }

    fn is_ready(&self, s: &State) -> bool {
        let owned = self.owner(s).is_some()
            || !self.profile.trim().is_empty() && if self.logins(s).next().is_some() { !self.picked(s).is_empty() } else { !self.dir.text.trim().is_empty() };
        let path = &self.folder.path.text;
        owned
            && match s.prefs.add_from {
                Source::Github => !self.clone_to(s).trim().is_empty(),
                Source::Folder => !path.is_empty() && (!self.creates || !self.called.text.trim().is_empty() || last_part(path).is_some()),
            }
    }
}

/// What is asked of the host once the profile is there.
struct Plan {
    turn: u64,
    host: String,
    act: String,
    method: &'static str,
    /// What the payload's object is named.
    of: &'static str,
    said: Value,
}

fn plan(s: &State) -> Plan {
    let ui = &s.adding;
    let mut said = json!({ "name": ui.name.text });
    let mut put = |key: &str, to: &str| {
        if !to.is_empty() {
            said[key] = to.into();
        }
    };
    put("key", &ui.key.text);
    let (method, of) = match s.prefs.add_from {
        Source::Github => {
            put("repo_path", ui.clone_to(s).trim());
            put("repo", &ui.repo.picked.as_ref().map(|r| r.full_name.clone()).unwrap_or_default());
            ("projects.clone", "clone")
        }
        Source::Folder => {
            put("repo_path", &ui.folder.path.text);
            if ui.creates {
                put("visibility", if ui.public { "public" } else { "private" });
                put("repo_name", ui.called.text.trim());
                put("owner", ui.owner.text.trim());
                ("projects.createOnGithub", "project")
            } else {
                ("projects.create", "project")
            }
        }
    };
    Plan { turn: ui.turn, host: ui.host.clone(), act: act_key(s), method, of, said }
}

fn wrapped(of: &str, said: Value) -> Value {
    Value::Object([(of.to_owned(), said)].into_iter().collect())
}

/// The id of what was made.
fn made(answer: Option<Value>) -> Option<String> {
    answer?["id"].as_str().map(str::to_owned)
}

fn save(s: &mut State) {
    let key = act_key(s);
    if s.adding.unpushed.is_some() || !s.adding.is_ready(s) || settings::busy(s, &key) {
        return;
    }
    let plan = plan(s);
    let ui = &s.adding;
    let profile = ui.profile.clone();
    if let Some(p) = ui.owner(s) {
        let id = p.id.clone();
        return add(s, plan, &id);
    }
    if ui.logins(s).next().is_some() {
        let ids = ui.picked(s);
        return add_profile(s, plan, &profile, &ids);
    }
    let config = json!({ "config": { "name": profile, "config_dir": ui.dir.text.trim() } });
    let host = plan.host.clone();
    act(s, key, &host, "configs.create", config, move |s, answer, _| {
        if let Some(id) = made(answer) {
            add_profile(s, plan, &profile, &[id]);
        }
    });
}

fn add_profile(s: &mut State, plan: Plan, name: &str, configs: &[String]) {
    let profile = json!({ "profile": { "name": name, "claude_config_ids": configs } });
    let (key, host) = (plan.act.clone(), plan.host.clone());
    act(s, key, &host, "profiles.create", profile, move |s, answer, _| {
        if let Some(id) = made(answer) {
            add(s, plan, &id);
        }
    });
}

fn add(s: &mut State, plan: Plan, profile: &str) {
    let Plan { turn, host, act: key, method, of, mut said } = plan;
    said["profile_id"] = profile.into();
    let at = host.clone();
    act(s, key, &at, method, wrapped(of, said), move |s, answer, _| {
        let open = settings::is_open(s, &Dialog::AddProject) && s.adding.turn == turn;
        let Some(answer) = answer.filter(|_| open) else { return };
        let project = if answer["project"].is_object() { &answer["project"] } else { &answer };
        let project: Project = serde_json::from_value(project.clone()).unwrap_or_default();
        let github = &answer["github"];
        if let Some(why) = github["push_error"].as_str().filter(|why| !why.is_empty()) {
            let repo = github["full_name"].as_str().unwrap_or_default().to_owned();
            s.adding.unpushed = Some(Unpushed { host, id: project.id, repo, path: project.repo_path, why: why.to_owned() });
            return;
        }
        show(s, host, project.id);
    });
}

/// Shows the new project. The board may only hear of it in a moment.
fn show(s: &mut State, host: String, id: String) {
    settings::shut(s, &Dialog::AddProject);
    if s.project(&host, &id).is_some() { projects::show(s, &host, &id) } else { s.show(Scope::Project { host, id }) }
}

/// Asks for what is written once no more is, and starts in the host's own folder.
pub fn poll(s: &mut State, now: i64, tx: &mut Tx) -> bool {
    if !settings::is_open(s, &Dialog::AddProject) || s.adding.unpushed.is_some() {
        return false;
    }
    match s.prefs.add_from {
        Source::Folder => folder::poll(s, now, tx),
        Source::Github => repo::poll(s, now, tx),
    }
}

fn source(s: &State) -> El {
    let all = [("folder", "Folder"), ("github", "GitHub")];
    let now = if s.prefs.add_from == Source::Github { "github" } else { "folder" };
    form::segments("add/from", "Add it from", &all, now, |s, id| {
        s.prefer(|p| p.add_from = if id == "github" { Source::Github } else { Source::Folder });
        hush(s);
    })
}

fn github_fields(s: &State) -> Vec<El> {
    let ui = &s.adding;
    let owner = ui.account(s).and_then(|a| a.rsplit('/').next().map(str::to_owned)).unwrap_or_else(|| "your account".into());
    let seen = if ui.public { "public" } else { "private" };
    let seen = form::segments("add/visibility", "Visibility", &[("private", "Private"), ("public", "Public")], seen, |s, id| s.adding.public = id == "public");
    let who = form::input("add/owner", "Owner", &owner, &ui.owner).on_edit(|s: &mut State| &mut s.adding.owner);
    let called = last_part(&ui.folder.path.text).unwrap_or("name").to_owned();
    let called = form::input("add/called", "Repository name", &called, &ui.called).on_edit(|s: &mut State| &mut s.adding.called);
    let half = |el: El| col().w(0.0).grow(1.0).child(el);
    let who = field("Owner", "An organization, or leave empty for the profile's GitHub account.", who);
    let both = row().key("both").w_full().items_end().gap(14.0).child(half(who)).child(half(form::field("Repository name", None, called)));
    vec![row().key("seen").child(seen), both]
}

/// What the profile is made with on a host that doesn't have it.
fn new_profile(s: &State) -> El {
    let ui = &s.adding;
    if ui.logins(s).next().is_some() {
        let picker = configs::picker(s, "add/configs", &ui.host, &ui.configs, |s| Some(&mut s.adding.configs));
        let label = format!("Configs for \"{}\" on this host", ui.profile);
        return form::field(&label, Some("This host has no such profile yet; it's created with these configs."), picker);
    }
    let label = format!("Claude config directory for \"{}\" on this host", ui.profile);
    let dir = form::input("add/dir", &label, "~/.claude", &ui.dir).font(MONO).on_edit(|s: &mut State| &mut s.adding.dir);
    form::field(&label, Some("This host has no such profile yet; it's created with this directory."), dir)
}

fn hosts(s: &State) -> Option<El> {
    let all: Vec<&Host> = s.board.hosts.iter().filter(|h| holds_projects(h)).collect();
    let lines = all.iter().map(|h| (h.id.clone(), if h.local { format!("{} (this host)", h.name) } else { h.name.clone() })).collect();
    let select = || {
        form::select("add/host", "Host", lines, &s.adding.host, |s, id| {
            let ui = &mut s.adding;
            if ui.host != id {
                id.clone_into(&mut ui.host);
                (ui.configs, ui.folder, ui.repo) = Default::default();
                hush(s);
            }
        })
    };
    (all.len() > 1).then(|| field("Host", "The machine the repository is on. Its agents run there.", select().w_full()))
}

fn not_pushed(it: &Unpushed) -> El {
    let said = |what: String| text(what).font(type_::NAV).color(theme::fg()).w_full().wrap().selectable(true);
    let (host, id) = (it.host.clone(), it.id.clone());
    let go = ui::button("add/open", "Open project", Kind::Primary, Look::default()).on_press(move |s: &mut State| show(s, host.clone(), id.clone()));
    let body = vec![
        said(format!("Created {} on GitHub and added the project, but its commits weren't pushed:", it.repo)).key("made"),
        ui::error_text(&it.why).key("why").font(MONO),
        said(format!("The repository on GitHub is empty. Once that's sorted out, push it from {} with git push -u origin HEAD.", it.path)).key("then"),
    ];
    ui::dialog("add", "Project added, but not pushed", 576.0, body, row().w_full().justify_end().child(go), settings::close)
}

pub fn view(s: &State, height: f32) -> El {
    let ui = &s.adding;
    if let Some(it) = &ui.unpushed {
        return not_pushed(it);
    }
    let github = s.prefs.add_from == Source::Github;
    let mut body = vec![row().key("source").child(source(s))];
    body.extend(hosts(s));
    let names = profile_names(&s.board.profiles);
    if names.len() > 1 {
        let lines = names.iter().map(|n| ((*n).to_owned(), (*n).to_owned())).collect();
        let select = form::select("add/profile", "Profile", lines, &ui.profile, |s, id| id.clone_into(&mut s.adding.profile));
        body.push(field("Profile", "The profile the project's agents run under.", select.w_full()));
    }
    let to = ui.clone_to(s);
    if github {
        body.push(form::field("Repository", None, repo::view(s)));
        body.extend(ui.repo.picked.as_ref().map(|r| repo::where_to(s, r, &to)));
    } else {
        body.push(form::field("Repository folder", None, folder::view(s)));
        let creates =
            ui::check_box("add/creates", "Create a GitHub repository for it", ui.creates).on_press(|s: &mut State| s.adding.creates = !s.adding.creates);
        body.push(col().key("github").w_full().gap(10.0).child(row().child(creates)).children(ui.creates.then(|| github_fields(s)).into_iter().flatten()));
    }
    if ui.owner(s).is_none() {
        body.push(new_profile(s).key("profile"));
    }
    let called = last_part(if github { &to } else { &ui.folder.path.text }).unwrap_or("Project").to_owned();
    let name = form::input("add/name", "Name", &called, &ui.name).on_edit(|s: &mut State| &mut s.adding.name);
    let key = form::input("add/key", "Key", "auto", &ui.key).on_edit(|s: &mut State| &mut s.adding.key).on_input_change(|s: &mut State, _: &mut Tx| {
        let edit = &mut s.adding.key;
        let said: String = edit.text.to_uppercase().chars().take(6).collect();
        if said != edit.text {
            edit.set_selection(0, edit.text.len());
            edit.insert(&said);
        }
    });
    let name = col().w(0.0).grow(1.0).child(form::field("Name", None, name));
    body.push(row().key("names").w_full().gap(14.0).child(name).child(col().w(120.0).child(form::field("Key", None, key))));
    let act = act_key(s);
    let busy = settings::busy(s, &act);
    let does = match (github, ui.creates, busy) {
        (true, _, true) => "Cloning…",
        (true, _, false) => "Clone and add project",
        (_, true, true) => "Creating…",
        (_, true, false) if ui.public => "Create public repository and add project",
        (_, true, false) => "Create private repository and add project",
        _ => "Add project",
    };
    Sheet { key: "add", title: "Add project", width: 576.0, body, left: None, does, off: !ui.is_ready(s), act: &act, save }.view(s, height)
}

/// A line of what can be picked. `on` is the one that the keys are at.
fn choice(key: String, label: &str, on: bool) -> El {
    let shape = ui::tap(key, label.to_owned()).role("option").w_full().h(28.0).px(8.0).gap(8.0).radius(6.0).hover(theme::hover());
    if on { shape.fill(theme::raised()) } else { shape }
}

/// What there is to pick, below its field.
fn list(label: &str, key: &str, lines: Vec<El>) -> El {
    let list = ui::scroller(key.to_owned()).role("listbox").label(label).h(200.0).padding(4.0);
    list.radius(8.0).border(1.0, theme::line()).fill(theme::panel2()).children(lines)
}

/// The next of `count` after `at`, or the one before it, where none may be picked.
fn step(at: Option<usize>, count: usize, down: bool) -> Option<usize> {
    let to = match at {
        _ if count == 0 => return None,
        None if down => 0,
        Some(i) if down => (i + 1) % count,
        None | Some(0) => count - 1,
        Some(i) => (i - 1).min(count - 1),
    };
    Some(to)
}

/// Looks in a folder of the host, as once it has been written.
pub fn look_in(s: &mut State, path: &str) {
    s.adding.folder.begin(path);
}

/// Has it added on another host, for a profile that isn't there, with a repository on GitHub.
pub fn elsewhere(s: &mut State, host: &str) {
    let ui = &mut s.adding;
    (ui.host, ui.profile, ui.creates) = (host.to_owned(), "Personal".into(), true);
}
