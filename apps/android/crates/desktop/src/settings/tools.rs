//! The skills and MCP servers that agents have from the board, for all of a host, and the dialogs they are written in
//! (apps/web/src/components/settings/agentTools).

use std::collections::HashSet;

use huntaway_client::logic::badges::plural;
use huntaway_client::logic::kanban::{can_run_agents, time_ago};
use huntaway_client::logic::toolbox::{Fields, Global, Server, Skill, Source, TEMPLATE, Tool, parse, pretty};
use huntaway_client::model::{Host, Profile};
use rune::tok::TextStyle;
use rune::{El, TextEdit, Tx, col, row, text};
use serde_json::{Map, Value, json};

use super::{Dialog, Heading, Sheet, act, boxed, busy, change, faint, help, open, panel as page, refused_in, shut, warning};
use crate::composer::growing;
use crate::confirm::{self, Confirm};
use crate::reads::Got;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

/// What tells what there is: a host's own, and a project's.
pub const READS: &[&str] = &["agentTools.get", "agentTools.project"];
const SKILL: &str = "tool/skill";
const SERVER: &str = "tool/server";
const SOURCE: &str = "tool/source";
/// A repository with more skills than this is folded at first.
const FEW: usize = 6;

/// Whose skills and servers they are: a project's, or its host's for all of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owner {
    pub host: String,
    pub project: Option<String>,
}

#[derive(Default)]
struct SkillForm {
    of: Owner,
    /// The one that is changed: its id and name.
    had: Option<(String, String)>,
    content: TextEdit,
}

#[derive(Default)]
struct ServerForm {
    of: Owner,
    had: Option<(String, String)>,
    name: TextEdit,
    /// What it was, for what of it there is no field for.
    base: Map<String, Value>,
    kind: String,
    command: TextEdit,
    args: TextEdit,
    env: TextEdit,
    url: TextEdit,
    headers: TextEdit,
    /// It is written in JSON instead.
    json: Option<TextEdit>,
    wrong: Option<String>,
}

#[derive(Default)]
struct SourceForm {
    host: String,
    url: TextEdit,
    branch: TextEdit,
    subdir: TextEdit,
}

#[derive(Default)]
pub struct Ui {
    /// The host whose they are, once one was picked.
    host: String,
    /// What was unfolded that is folded at first, or the other way round.
    folds: HashSet<String>,
    skill: SkillForm,
    server: ServerForm,
    source: SourceForm,
}

impl ServerForm {
    fn fields(&self) -> Fields {
        let said = |edit: &TextEdit| edit.text.clone();
        Fields {
            kind: self.kind.clone(),
            command: said(&self.command),
            args: said(&self.args),
            env: said(&self.env),
            url: said(&self.url),
            headers: said(&self.headers),
        }
    }

    fn fill(&mut self, config: Map<String, Value>) {
        let f = Fields::of(&config);
        (self.kind, self.base) = (f.kind, config);
        let edits = [&mut self.command, &mut self.args, &mut self.env, &mut self.url, &mut self.headers];
        for (edit, said) in edits.into_iter().zip([f.command, f.args, f.env, f.url, f.headers]) {
            *edit = TextEdit::new(said);
        }
    }

    fn config(&self) -> Result<Map<String, Value>, String> {
        self.json.as_ref().map_or_else(|| self.fields().config(&self.base), |json| parse(&json.text))
    }
}

impl Ui {
    pub fn fill_skill(&mut self, of: &Owner, had: Option<&Skill>) {
        let content = TextEdit::new(had.map_or(TEMPLATE, |k| &k.content));
        self.skill = SkillForm { of: of.clone(), had: had.map(|k| (k.id.clone(), k.name.clone())), content };
    }

    pub fn fill_server(&mut self, of: &Owner, had: Option<&Server>) {
        self.server = ServerForm { of: of.clone(), had: had.map(|k| (k.id.clone(), k.name.clone())), ..ServerForm::default() };
        self.server.fill(had.map(|k| k.config.clone()).unwrap_or_default());
        self.server.name = TextEdit::new(had.map_or("", |k| &k.name));
    }
}

fn tools(s: &mut State) -> &mut Ui {
    &mut s.settings.tools
}

pub fn begin_skill(s: &mut State, of: &Owner, had: Option<&Skill>, tx: &mut Tx) {
    tools(s).fill_skill(of, had);
    s.settings.acts.remove(SKILL);
    open(s, Dialog::Skill);
    tx.focus_when_shown("skill/content", false);
}

fn save_skill(s: &mut State) {
    let f = &tools(s).skill;
    let (host, skill) = (f.of.host.clone(), json!({ "content": f.content.text }));
    let (method, payload) = match &f.had {
        Some((id, _)) => ("agentTools.updateSkill", json!({ "project_id": f.of.project, "id": id, "skill": skill })),
        None => ("agentTools.addSkill", json!({ "project_id": f.of.project, "skill": skill })),
    };
    act(s, SKILL, &host, method, payload, |s, answer, _| done(s, answer.is_some(), &Dialog::Skill));
}

fn done(s: &mut State, went: bool, of: &Dialog) {
    if went {
        shut(s, of);
        s.reread(READS);
    }
}

pub fn skill_view(s: &State, height: f32) -> El {
    let f = &s.settings.tools.skill;
    let hint = "The frontmatter's name (lowercase letters, numbers and hyphens) names the skill, and Claude reads its description to decide when to use it. Other frontmatter, such as allowed-tools, works as in any skill.";
    let field = ui::input("skill/content", "SKILL.md", "", &f.content).font(form::MONO).min_h(320.0).on_edit(|s: &mut State| &mut tools(s).skill.content);
    let body = vec![form::field("SKILL.md", Some(hint), growing(field, 8.0, (height - 320.0).max(200.0)).w_full())];
    let (title, does) = f.had.as_ref().map_or_else(|| ("New skill".to_owned(), "Add skill"), |(_, name)| (format!("Edit {name}"), "Save skill"));
    let left = Some(text("Ctrl+Enter to save").font(type_::SMALL).color(theme::faint()));
    Sheet { key: "skill", title: &title, width: 768.0, body, left, does, off: f.content.text.trim().is_empty(), act: SKILL, save: save_skill }.view(s, height)
}

pub fn begin_server(s: &mut State, of: &Owner, had: Option<&Server>, tx: &mut Tx) {
    tools(s).fill_server(of, had);
    s.settings.acts.remove(SERVER);
    open(s, Dialog::Server);
    tx.focus_when_shown("server/name", true);
}

fn save_server(s: &mut State) {
    let f = &mut tools(s).server;
    let name = f.name.text.trim().to_owned();
    if name.is_empty() {
        return;
    }
    let config = match f.config() {
        Ok(config) => config,
        Err(why) => return f.wrong = Some(why),
    };
    f.wrong = None;
    let (host, server) = (f.of.host.clone(), json!({ "name": name, "config": config }));
    let (method, payload) = match &f.had {
        Some((id, _)) => ("agentTools.updateServer", json!({ "project_id": f.of.project, "id": id, "server": server })),
        None => ("agentTools.addServer", json!({ "project_id": f.of.project, "server": server })),
    };
    act(s, SERVER, &host, method, payload, |s, answer, _| done(s, answer.is_some(), &Dialog::Server));
}

/// From the fields to JSON and back, unless what is written can't be read.
fn change_way(s: &mut State) {
    let f = &mut tools(s).server;
    match f.config() {
        Err(why) => f.wrong = Some(why),
        Ok(config) => {
            f.wrong = None;
            if f.json.take().is_some() {
                f.fill(config);
            } else {
                f.json = Some(TextEdit::new(pretty(&config)));
            }
        }
    }
}

pub fn server_view(s: &State, height: f32) -> El {
    let f = &s.settings.tools.server;
    let line = |key: &str, label: &str, hint: &str, edit: &TextEdit, at: fn(&mut ServerForm) -> &mut TextEdit| {
        form::input(format!("server/{key}"), label, hint, edit)
            .on_edit(move |s: &mut State| at(&mut tools(s).server))
            .on_submit(|s: &mut State, _: &mut Tx| save_server(s))
    };
    let lines = |key: &str, label: &str, about: &str, hint: &str, tall: f32, edit: &TextEdit, at: fn(&mut ServerForm) -> &mut TextEdit| {
        let field = ui::input(format!("server/{key}"), label, hint, edit).font(form::MONO).min_h(tall).on_edit(move |s: &mut State| at(&mut tools(s).server));
        form::field(label, Some(about), growing(field, 8.0, 320.0).w_full())
    };
    let name = form::field("Name", Some("Its tools are named mcp__<name>__<tool>."), line("name", "Name", "github", &f.name, |f| &mut f.name));
    let kinds = form::lines(&[("stdio", "stdio"), ("http", "HTTP"), ("sse", "SSE")]);
    let kind = f.json.is_none().then(|| {
        let select = form::select("server/kind", "Transport", kinds, &f.kind, |s, id| id.clone_into(&mut tools(s).server.kind));
        col().key("kind").w(130.0).child(form::field("Transport", None, select.w_full()))
    });
    let mut body = vec![row().key("top").w_full().items_start().gap(10.0).child(name.w(0.0).grow(1.0)).children(kind)];
    if let Some(json) = &f.json {
        body.push(lines("json", "Config", "An entry of mcpServers, as in .mcp.json.", "", 220.0, json, |f| f.json.get_or_insert_default()));
    } else if f.kind == "stdio" {
        let command = line("command", "Command", "npx", &f.command, |f| &mut f.command).font(form::MONO);
        body.push(form::field("Command", Some("Run on the project's host, in the agent's working directory."), command));
        body.push(lines("args", "Arguments", "One per line.", "-y\n@modelcontextprotocol/server-github", 62.0, &f.args, |f| &mut f.args));
        body.push(lines("env", "Environment", "KEY=value, one per line.", "GITHUB_TOKEN=…", 62.0, &f.env, |f| &mut f.env));
    } else {
        let url = line("url", "URL", "https://mcp.example.com/mcp", &f.url, |f| &mut f.url).font(form::MONO);
        body.push(form::field("URL", None, url));
        body.push(lines("headers", "Headers", "Name: value, one per line.", "Authorization: Bearer …", 62.0, &f.headers, |f| &mut f.headers));
    }
    body.extend(f.wrong.as_deref().map(|why| ui::error_text(why).key("wrong")));
    let way = if f.json.is_none() { "Edit as JSON" } else { "Edit as form" };
    let left = Some(ui::button("server/way", way, Kind::Ghost, Look::default()).on_press(change_way));
    let (title, does) = f.had.as_ref().map_or_else(|| ("Add MCP server".to_owned(), "Add server"), |(_, name)| (format!("Edit {name}"), "Save server"));
    Sheet { key: "server", title: &title, width: 576.0, body, left, does, off: f.name.text.trim().is_empty(), act: SERVER, save: save_server }.view(s, height)
}

fn begin_source(s: &mut State, host: &str, tx: &mut Tx) {
    tools(s).source = SourceForm { host: host.to_owned(), ..SourceForm::default() };
    s.settings.acts.remove(SOURCE);
    open(s, Dialog::Source);
    tx.focus_when_shown("source/url", true);
}

fn add_source(s: &mut State) {
    let f = &tools(s).source;
    let [url, branch, subdir] = [&f.url, &f.branch, &f.subdir].map(|e| e.text.trim().to_owned());
    if url.is_empty() {
        return;
    }
    let host = f.host.clone();
    let mut payload = json!({ "url": url });
    for (key, said) in [("ref", branch), ("subdir", subdir)] {
        if !said.is_empty() {
            payload[key] = said.into();
        }
    }
    act(s, SOURCE, &host, "agentTools.addSource", payload, |s, answer, _| done(s, answer.is_some(), &Dialog::Source));
}

pub fn source_view(s: &State, height: f32) -> El {
    let f = &s.settings.tools.source;
    let going = busy(s, SOURCE);
    let line = |key: &str, label: &str, hint: &str, edit: &TextEdit, at: fn(&mut SourceForm) -> &mut TextEdit| {
        form::input(format!("source/{key}"), label, hint, edit)
            .font(form::MONO)
            .disabled(going)
            .on_edit(move |s: &mut State| at(&mut tools(s).source))
            .on_submit(|s: &mut State, _: &mut Tx| add_source(s))
    };
    let body = vec![
        form::field(
            "Repository",
            Some(
                "A git URL, or owner/repo for GitHub, as in npx skills add. It's cloned on this host with its git setup, so a private repository needs credentials there. Every folder with a SKILL.md in it becomes a skill, off until you switch it on. Skills are instructions (and scripts) your agents follow, so only add repositories you trust.",
            ),
            line("url", "Repository", "danyuchn/asd-ste100-skill", &f.url, |f| &mut f.url),
        ),
        form::field(
            "Branch or tag (optional)",
            Some("The repository's default branch if left empty."),
            line("branch", "Branch or tag", "main", &f.branch, |f| &mut f.branch),
        ),
        form::field(
            "Subfolder (optional)",
            Some(
                "Only the skills in this folder of the repository, for one that has several sets, such as a language each. The whole repository if left empty.",
            ),
            line("subdir", "Subfolder", "skills/en", &f.subdir, |f| &mut f.subdir),
        ),
    ];
    let left = Some(text(if going { "Cloning…" } else { "Ctrl+Enter to add" }).font(type_::SMALL).color(theme::faint()));
    let title = "Add skills from a git repository";
    Sheet { key: "source", title, width: 576.0, body, left, does: "Add skills", off: f.url.text.trim().is_empty(), act: SOURCE, save: add_source }
        .view(s, height)
}

/// Asks before a skill or a server goes. `all` when it goes from every profile and project.
pub fn remove(s: &mut State, of: &Owner, server: bool, id: &str, name: &str) {
    let (what, does, method) =
        if server { ("MCP server", "Delete server", "agentTools.removeServer") } else { ("skill", "Delete skill", "agentTools.removeSkill") };
    let body = match of.project {
        Some(_) => format!("Delete the {what} \"{name}\"?"),
        None => format!("Delete \"{name}\" from every profile and project on this host?"),
    };
    let asked = Confirm {
        title: format!("Delete {what} {name}"),
        body,
        does,
        host: of.host.clone(),
        method,
        payload: json!({ "project_id": of.project, "id": id }),
        then: Box::new(|s, _| s.reread(READS)),
    };
    confirm::ask(s, asked);
}

/// What stands on a line of a skill or a server: a switch before it, and what can be done with it after.
pub struct Line {
    pub key: String,
    pub lead: Option<El>,
    pub muted: bool,
    pub right: Vec<El>,
    pub foot: Vec<El>,
}

impl Line {
    pub fn view(self, it: &impl Tool) -> El {
        let name = text(it.name().to_owned()).font(type_::NAV).color(if self.muted { theme::muted() } else { theme::fg() }).w_full().truncate();
        let about = text(it.about()).font(type_::SMALL).color(theme::faint()).w_full().max_lines(2);
        let words = col().w(0.0).grow(1.0).gap(1.0).child(name).child(about);
        let line = row().w_full().items_center().gap(10.0).children(self.lead).child(words).children(self.right);
        col().key(self.key).role("group").label(it.name().to_owned()).w_full().px(16.0).py(8.0).gap(4.0).child(line).children(self.foot)
    }
}

/// Whether a server's tools run without being asked about.
pub fn allows(of: &Owner, key: &str, it: &Server) -> El {
    let (of, id, on, at) = (of.clone(), it.id.clone(), !it.auto_allow, format!("{key}/allow"));
    ui::check_box(at.clone(), "Allow all tools", it.auto_allow).help("Run this server's tools without asking for approval").on_press(move |s: &mut State| {
        change(s, at.clone(), &of.host, "agentTools.updateServer", json!({ "project_id": of.project, "id": id, "server": { "auto_allow": on } }), READS);
    })
}

/// The buttons that change and delete a skill or a server.
pub fn edits(of: &Owner, key: &str, it: Result<&Skill, &Server>) -> Vec<El> {
    let (name, id) = match it {
        Ok(k) => (k.name.clone(), k.id.clone()),
        Err(k) => (k.name.clone(), k.id.clone()),
    };
    let (skill, server) = (it.ok().cloned(), it.err().cloned());
    let (a, b, is_server) = (of.clone(), of.clone(), server.is_some());
    let label = format!("Delete {name}");
    vec![
        ui::button(format!("{key}/edit"), "Edit", Kind::Ghost, Look::default()).on_press(move |s: &mut State, tx: &mut Tx| match (&skill, &server) {
            (Some(k), _) => begin_skill(s, &a, Some(k), tx),
            (_, k) => begin_server(s, &a, k.as_ref(), tx),
        }),
        ui::icon_button(format!("{key}/delete"), &label, &icons::TRASH_2, 28.0).on_press(move |s: &mut State| remove(s, &b, is_server, &id, &name)),
    ]
}

/// One of the profiles that something is on by default in, or that all of a repository's are.
fn profile_chip(key: String, host: &str, on: bool, label: String, payload: Value, about: String) -> El {
    let (host, at) = (host.to_owned(), key.clone());
    let ink = if on { theme::fg() } else { theme::muted() };
    ui::tap(key, format!("{label}: {about}"))
        .a11y_selected(on)
        .h(20.0)
        .px(8.0)
        .radius(10.0)
        .fill(if on { theme::accent().alpha(0.18) } else { theme::raised() })
        .border(1.0, if on { theme::accent().alpha(0.5) } else { theme::line() })
        .hover(theme::hover())
        .help(about)
        .child(text(label).font(type_::FAINT).color(ink))
        .on_press(move |s: &mut State| change(s, at.clone(), &host, "agentTools.setSwitch", payload.clone(), READS))
}

/// A host's skills and servers, and the profiles that each is on by default in.
struct Panel<'a> {
    s: &'a State,
    of: Owner,
    tools: &'a Global,
    profiles: Vec<&'a Profile>,
}

impl Panel<'_> {
    fn chips(&self, said: &str, one: impl Fn(&&Profile) -> El) -> Option<El> {
        let said = text(said.to_owned()).font(type_::FAINT).color(theme::faint());
        let line = row().key("chips").w_full().flex_wrap().items_center().gap(6.0).child(said);
        (!self.profiles.is_empty()).then(|| line.children(self.profiles.iter().map(one)))
    }

    fn row(&self, it: Result<&Skill, &Server>) -> El {
        let (id, own) = match it {
            Ok(k) => (&k.id, k.source_id.is_none() && !k.builtin),
            Err(k) => (&k.id, true),
        };
        let key = format!("tool/{id}");
        let chips = self.chips("On by default in", |p| {
            let on = self.tools.is_on(&p.id, id);
            let (is, turn) = if on { ("On", "off") } else { ("Off", "on") };
            let about = format!("{is} by default in {}'s projects. Click to turn {turn}.", p.name);
            let to = if on { Value::Null } else { true.into() };
            let payload = json!({ "scope": "profile", "scope_id": p.id, "item_id": id, "enabled": to });
            profile_chip(format!("{key}/{}", p.id), &self.of.host, on, p.name.clone(), payload, about)
        });
        let allow = it.err().map(|k| allows(&self.of, &key, k));
        let buttons = if own { edits(&self.of, &key, it) } else { Vec::new() };
        let foot = chips.into_iter().chain(refused_in(self.s, &format!("{key}/"))).collect();
        let line = Line { key: id.clone(), lead: None, muted: false, right: allow.into_iter().chain(buttons).collect(), foot };
        match it {
            Ok(k) => line.view(k),
            Err(k) => line.view(k),
        }
    }

    fn source(&self, src: &Source) -> El {
        let s = self.s;
        let all: Vec<&Skill> = self.tools.skills.iter().filter(|k| k.source_id.as_ref() == Some(&src.id)).collect();
        let key = format!("source/{}", src.id);
        let open = (all.len() <= FEW) != s.settings.tools.folds.contains(&key);
        let bits = [
            src.branch.as_ref().map(|b| format!("branch {b}")),
            src.subdir.as_ref().map(|d| format!("folder {d}")),
            src.commit.as_ref().map(|c| format!("commit {}", c.get(..7).unwrap_or(c))),
            src.synced_at.as_ref().map(|at| format!("updated {}", time_ago(at, s.now))),
        ];
        let about = bits.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let small = |said: String| text(said).font(type_::SMALL).color(theme::faint()).w_full().truncate();
        let name = row()
            .items_center()
            .gap(6.0)
            .child(ui::icon(&icons::GIT_BRANCH, 12.0, theme::muted()))
            .child(text(src.name.clone()).font(TextStyle::new(13.0, 500.0)).color(theme::fg()))
            .child(text(plural(all.len(), "skill")).font(type_::SMALL).color(theme::faint()));
        let fold = key.clone();
        let words = ui::tap(format!("{key}/fold"), src.name.clone())
            .expanded(open)
            .w(0.0)
            .grow(1.0)
            .gap(8.0)
            .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 13.0, theme::faint()))
            .child(col().w(0.0).grow(1.0).gap(1.0).child(name).child(small(src.url.clone())).children((!about.is_empty()).then(|| small(about))))
            .on_press(move |s: &mut State| toggle(s, &fold));
        let (up, host, id) = (format!("{key}/update"), self.of.host.clone(), src.id.clone());
        let updating = busy(s, &up);
        let look = Look { icon: Some(&icons::REFRESH_CW), busy: updating, ..Look::default() };
        let update = ui::button(up.clone(), if updating { "Updating…" } else { "Update" }, Kind::Ghost, look)
            .help("Clone the repository again and bring its skills up to date")
            .on_press(move |s: &mut State| change(s, up.clone(), &host, "agentTools.updateSource", json!({ "id": id }), READS));
        let (host, gone, count) = (self.of.host.clone(), src.clone(), all.len());
        let remove = ui::icon_button(format!("{key}/remove"), &format!("Remove {} and its skills", src.name), &icons::TRASH_2, 28.0);
        let remove = remove.on_press(move |s: &mut State| {
            let asked = Confirm {
                title: format!("Remove {}", gone.name),
                body: format!("Remove \"{}\" and its {} from every profile and project on this host?", gone.name, plural(count, "skill")),
                does: "Remove source",
                host: host.clone(),
                method: "agentTools.removeSource",
                payload: json!({ "id": gone.id }),
                then: Box::new(|s, _| s.reread(READS)),
            };
            confirm::ask(s, asked);
        });
        let head = row().w_full().items_center().gap(6.0).child(words).child(update).child(remove);
        let mut top = vec![head];
        top.extend(src.error.as_ref().map(|why| ui::error_text(&format!("The last update failed, so these skills are as they were: {why}")).key("error")));
        if !src.notes.is_empty() {
            let at = format!("{key}/notes");
            let open = s.settings.tools.folds.contains(&at);
            let title = format!("{} in the repository left out", plural(src.notes.len(), "thing"));
            let of = at.clone();
            let line = ui::tap(at, title.clone())
                .expanded(open)
                .gap(4.0)
                .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 11.0, theme::faint()))
                .child(text(title).font(type_::SMALL).color(theme::faint()))
                .on_press(move |s: &mut State| toggle(s, &of));
            let notes = open.then(|| col().key("left-out").w_full().pl(16.0).children(src.notes.iter().map(|n| faint(format!("• {n}")))));
            top.push(col().key("notes").w_full().gap(2.0).child(line).children(notes));
        }
        if !all.is_empty() {
            top.extend(self.chips("All skills on by default in", |p| {
                let count = all.iter().filter(|k| self.tools.is_on(&p.id, &k.id)).count();
                let every = count == all.len();
                let about = if every {
                    format!("All on by default in {}'s projects. Click to turn them all off.", p.name)
                } else {
                    format!("{count} of {} on in {}. Click to turn them all on.", all.len(), p.name)
                };
                let label = if count > 0 && !every { format!("{} ({count})", p.name) } else { p.name.clone() };
                let to = if every { Value::Null } else { true.into() };
                let payload = json!({ "scope": "profile", "scope_id": p.id, "source_id": src.id, "enabled": to });
                profile_chip(format!("{key}/on/{}", p.id), &self.of.host, every, label, payload, about)
            }));
        }
        top.extend(refused_in(s, &format!("{key}/")));
        let mut lines = vec![col().key("top").w_full().px(14.0).py(10.0).gap(6.0).children(top)];
        if open {
            lines.extend(all.into_iter().map(|k| self.row(Ok(k))));
        }
        boxed(&key, lines).role("group").label(src.name.clone())
    }

    fn view(&self) -> Vec<El> {
        let t = self.tools;
        let mut all = Vec::new();
        if self.profiles.is_empty() {
            let name = self.s.host(&self.of.host).map_or("This host", |h| h.name.as_str());
            let said = format!("{name} has no profiles, so its skills and MCP servers reach no agent and there is nothing to switch on.");
            all.push(warning(format!("{said} Pick the host your projects run on.")).key("no-profiles"));
        }
        if t.skills.is_empty() && t.mcp_servers.is_empty() && t.skill_sources.is_empty() {
            all.push(faint("No global skills or MCP servers on this host yet.").key("none"));
        }
        let list = |key: &str, title: El, lines: Vec<El>| {
            let title = row().key("title").items_center().gap(6.0).child(title);
            (!lines.is_empty()).then(|| col().key(format!("list/{key}")).w_full().gap(8.0).child(title).child(boxed(key, lines)))
        };
        let own = t.skills.iter().filter(|k| k.source_id.is_none() && !k.builtin).map(|k| self.row(Ok(k))).collect();
        all.extend(list("skills", form::section_title("Skills"), own));
        all.extend(t.skill_sources.iter().map(|src| self.source(src)));
        let about = "These come with the board and can't be edited. Every learning thread has them, whatever is switched on here.\nOther tasks have them only where they're switched on. A skill of yours with the same name takes the place of one.";
        let title = row().items_center().gap(6.0).child(form::section_title("Built into the board")).child(help("the built-in skills", about));
        all.extend(list("builtin", title, t.skills.iter().filter(|k| k.builtin).map(|k| self.row(Ok(k))).collect()));
        all.extend(list("servers", form::section_title("MCP servers"), t.mcp_servers.iter().map(|k| self.row(Err(k))).collect()));
        all
    }
}

/// Folds or unfolds something.
pub fn toggle(s: &mut State, key: &str) {
    let folds = &mut tools(s).folds;
    if !folds.remove(key) {
        folds.insert(key.to_owned());
    }
}

/// The host whose they are: the picked one, else the first that runs agents, one with a profile before the others.
fn shown_host(s: &State) -> Option<&Host> {
    let runs: Vec<&Host> = s.board.hosts.iter().filter(|h| can_run_agents(h)).collect();
    let has = |h: &&Host| s.board.profiles.iter().any(|p| p.host_id == h.id);
    let profiled: Vec<&Host> = runs.iter().copied().filter(has).collect();
    let first = |all: &[&'_ Host]| all.iter().find(|h| h.local).or(all.first()).map(|h| h.id.clone());
    let id = first(&profiled).or_else(|| first(&runs)).or_else(|| s.board.local_host_id.clone());
    s.host(&s.settings.tools.host).or_else(|| s.host(&id?))
}

pub fn panel(s: &State) -> El {
    let host = shown_host(s);
    let id = host.map_or_else(String::new, |h| h.id.clone());
    let look = |icon| Look { icon: Some(icon), disabled: host.is_none(), ..Look::default() };
    let (git, skill, server) = (id.clone(), Owner { host: id.clone(), project: None }, Owner { host: id.clone(), project: None });
    let heading = Heading {
        title: "Skills and MCP",
        about: "Skills and MCP servers for agents, kept on the host rather than in a repository. Saved as you change them.".into(),
        help: Some(
            "Each profile switches them on or off by default for its projects, and a project can override that in its settings, or add its own.\nSkills can also come from a git repository, as with npx skills: add the repository, then switch on the skills you want.",
        ),
        right: vec![
            ui::button("tools/git", "Add from git", Kind::Secondary, look(&icons::GIT_BRANCH))
                .on_press(move |s: &mut State, tx: &mut Tx| begin_source(s, &git, tx)),
            ui::button("tools/skill", "New skill", Kind::Secondary, look(&icons::PLUS))
                .on_press(move |s: &mut State, tx: &mut Tx| begin_skill(s, &skill, None, tx)),
            ui::button("tools/server", "Add MCP server", Kind::Secondary, look(&icons::PLUS))
                .on_press(move |s: &mut State, tx: &mut Tx| begin_server(s, &server, None, tx)),
        ],
    };
    let Some(host) = host else { return page(heading, Vec::new()) };
    let mut body = Vec::new();
    let mut hosts: Vec<&Host> = s.board.hosts.iter().filter(|h| can_run_agents(h)).collect();
    if hosts.iter().any(|h| h.id != host.id) {
        let away = !hosts.iter().any(|h| h.id == host.id);
        hosts.extend(away.then_some(host));
        let named = |h: &&Host| {
            let more = if h.local {
                " (this host)"
            } else if can_run_agents(h) {
                ""
            } else {
                " (offline)"
            };
            (h.id.clone(), format!("{}{more}", h.name))
        };
        let select = form::select("tools/host", "Host", hosts.iter().map(named).collect(), &host.id, |s, id| id.clone_into(&mut tools(s).host));
        body.push(row().key("whose").child(select.w(240.0)));
    }
    if !can_run_agents(host) {
        body.push(warning(format!("{} is offline: its skills and MCP servers can't be read or changed until it's back.", host.name)).key("offline"));
    }
    match s.read_as::<Global>(&host.id, "agentTools.get", Value::Null, None) {
        Got::Asking => body.push(ui::spinner(14.0, theme::faint())),
        Got::Refused(why) => body.push(ui::error_text(&why).key("refused")),
        Got::Is(tools) => {
            let profiles = s.board.profiles.iter().filter(|p| p.host_id == host.id).collect();
            body.extend(Panel { s, of: Owner { host: host.id.clone(), project: None }, tools: &tools, profiles }.view());
        }
    }
    page(heading, vec![col().key("tools").w_full().gap(20.0).children(body)])
}
