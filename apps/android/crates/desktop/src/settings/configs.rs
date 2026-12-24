//! The logins agents run with on each host (apps/web/src/components/settings/ClaudeConfigs.tsx).

use huntaway_client::logic::configs::{ACP, AGENTS, agent, agent_of, command, default_dir, dir, is_antigravity, named, proxy};
use huntaway_client::logic::kanban::can_run_agents;
use huntaway_client::model::{Config, Host};
use rune::tok::TextStyle;
use rune::{El, TextEdit, Tx, col, row, spacer, text};
use serde_json::{Value, json};

use super::{Dialog, Heading, Sheet, act, boxed, change, close, faint, field, open, panel as page, part, refused_in, shut, switched};
use crate::confirm::{self, Confirm};
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

/// The ids a form has picked, the first its default.
pub type Picked = fn(&mut State) -> Option<&mut Vec<String>>;

/// A config that is written.
#[derive(Default)]
struct Form {
    host: String,
    /// The one that is changed; its id is empty for a new one.
    had: Config,
    /// Its name is given, as it is another host's too.
    fixed: bool,
    agent: &'static str,
    name: TextEdit,
    dir: TextEdit,
    command: TextEdit,
    url: TextEdit,
    key: TextEdit,
    management: TextEdit,
    /// The form that it is made for.
    made: Option<Picked>,
}

/// A login that goes to another host.
#[derive(Default)]
struct Copy {
    from: Config,
    to: String,
    dir: TextEdit,
    replaces: bool,
    done: Option<Vec<String>>,
}

#[derive(Default)]
pub struct Ui {
    form: Form,
    copy: Copy,
}

const SAVE: &str = "config/save";
const COPY: &str = "config/copy";

fn form(s: &mut State) -> &mut Form {
    &mut s.settings.config.form
}

fn blank(edit: &TextEdit) -> bool {
    edit.text.trim().is_empty()
}

fn begin(s: &mut State, host: &str, had: Option<&Config>, name: Option<&str>, made: Option<Picked>, tx: &mut Tx) {
    fill(s, host, had, name, made);
    tx.focus_when_shown(if name.is_some() { "config/dir" } else { "config/name" }, true);
}

/// Opens the form of `had`, or of a new config on `host`, which has another host's name if it is given one.
pub fn fill(s: &mut State, host: &str, had: Option<&Config>, name: Option<&str>, made: Option<Picked>) {
    let same = || s.board.configs.iter().find(|c| Some(c.name.as_str()) == name);
    let is = had.or_else(same).map_or("claude", |c| agent_of(c).id);
    let own = had.cloned().unwrap_or_default();
    let edit = |said: Option<&str>| TextEdit::new(said.unwrap_or_default());
    let new = Form {
        host: host.to_owned(),
        fixed: name.is_some(),
        agent: is,
        name: edit(had.map(|c| c.name.as_str()).or(name)),
        dir: had.map_or_else(|| TextEdit::new(default_dir(is, name)), |c| edit(c.config_dir.as_deref())),
        command: edit(own.command.as_deref()),
        url: edit(own.api_url.as_deref()),
        had: own,
        made,
        ..Form::default()
    };
    *form(s) = new;
    s.settings.acts.remove(SAVE);
    open(s, Dialog::Config);
}

/// The proxy its directory's own settings name, while the form names none.
fn settings_proxy(f: &Form) -> Option<&str> {
    let same = f.had.config_dir.as_deref().unwrap_or_default() == f.dir.text.trim();
    f.had.settings_api_url.as_deref().filter(|u| f.agent == "claude" && blank(&f.url) && same && !u.is_empty())
}

fn payload(f: &Form) -> Value {
    let said = |edit: &TextEdit| edit.text.trim().to_owned();
    let mut config = json!({ "name": said(&f.name), "config_dir": said(&f.dir), "agent": f.agent });
    if f.agent == "acp" {
        config["command"] = if blank(&f.command) { Value::Null } else { said(&f.command).into() };
    }
    let mut put = |key: &str, to: Value| config[key] = to;
    let had = f.had.api_url.as_deref().is_some_and(|u| !u.is_empty());
    let (proxied, settings) = (f.agent == "claude" && !blank(&f.url), settings_proxy(f).is_some());
    if proxied {
        put("api_url", said(&f.url).into());
        if !blank(&f.key) {
            put("api_key", said(&f.key).into());
        }
    } else if had {
        put("api_url", Value::Null);
        put("api_key", Value::Null);
        if !settings {
            put("management_key", Value::Null);
        }
    }
    if (proxied || settings) && !blank(&f.management) {
        put("management_key", said(&f.management).into());
    }
    config
}

fn save(s: &mut State) {
    let f = form(s);
    if blank(&f.name) {
        return;
    }
    let (host, id, config, made) = (f.host.clone(), f.had.id.clone(), payload(f), f.made);
    let (method, payload) =
        if id.is_empty() { ("configs.create", json!({ "config": config })) } else { ("configs.update", json!({ "id": id, "patch": config })) };
    act(s, SAVE, &host, method, payload, move |s, answer, _| {
        let Some(answer) = answer else { return };
        if let (Some(id), Some(all)) = (answer["id"].as_str(), made.and_then(|made| made(s))) {
            all.push(id.to_owned());
        }
        // The keys that were written aren't kept.
        *form(s) = Form::default();
        shut(s, &Dialog::Config);
    });
}

pub fn form_view(s: &State, height: f32) -> El {
    let f = &s.settings.config.form;
    let info = agent(f.agent);
    let host = s.host(&f.host).map_or("this host", |h| h.name.as_str());
    let new = f.had.id.is_empty();
    let line = |key: &str, label: &str, hint: &str, edit: &TextEdit, at: fn(&mut Form) -> &mut TextEdit| {
        form::input(format!("config/{key}"), label, hint, edit).on_edit(move |s: &mut State| at(form(s))).on_submit(|s: &mut State, _: &mut Tx| save(s))
    };
    let name = line("name", "Name", "work / personal", &f.name, |f| &mut f.name).disabled(f.fixed);
    let kinds = AGENTS.map(|a| (a.id, a.label));
    let which = form::segments("config/agent", "Agent", &kinds, f.agent, |s, id| {
        let f = form(s);
        // A directory that nobody chose is the agent's.
        let name = f.fixed.then(|| f.name.text.clone());
        if f.had.id.is_empty() && f.dir.text == default_dir(f.agent, name.as_deref()) {
            f.dir = TextEdit::new(default_dir(id, name.as_deref()));
        }
        f.agent = id;
    });
    let which = row().key("which").child(which);
    let mut body = vec![
        form::field("Name", None, name),
        if new { form::field("Agent", None, which) } else { field("Agent", "Threads that have started keep the agent their conversation is with.", which) },
    ];
    let acp = f.agent == "acp";
    if acp {
        body.push(field(
            "Command",
            "Any agent that speaks the Agent Client Protocol, as its program and arguments. Blank runs Google's Antigravity CLI (agy acp); sign in by running agy once.",
            line("command", "Command", ACP, &f.command, |f| &mut f.command).font(form::MONO),
        ));
    }
    let about = match f.agent {
        "acp" => {
            "On that host. Blank is the agent's own (~/.gemini for Antigravity). Set, it's passed as GEMINI_HOME, so the config has its own login, settings and history: run GEMINI_HOME=… agy there once to sign in.\nChanging it moves agents to the new directory, but threads already started keep their conversation in the old one."
        }
        "codex" => {
            "On that host. Passed as CODEX_HOME, so each config has its own login, settings and history. Run CODEX_HOME=… codex there once to log in, or copy a login from another host.\nChanging it moves agents to the new directory, but threads already started keep their conversation in the old one."
        }
        _ => {
            "On that host. Passed as CLAUDE_CONFIG_DIR, so each config has its own login, settings and history. Run CLAUDE_CONFIG_DIR=… claude there once to log in, or copy a login from another host.\nChanging it moves agents to the new directory, but threads already started keep their conversation in the old one."
        }
    };
    let label = if acp { "Config directory (optional)" } else { "Config directory" };
    body.push(field(label, about, line("dir", label, if acp { info.dir } else { "" }, &f.dir, |f| &mut f.dir).font(form::MONO)));
    if f.agent == "claude" {
        body.push(field(
            "Proxy (optional)",
            "An Anthropic-compatible proxy, such as CLIProxyAPI pooling several subscriptions. Its agents, titles and terminals send their requests there (ANTHROPIC_BASE_URL) instead of using the directory's login; its settings, skills and history are still used.",
            line("url", "Proxy", "http://192.168.1.10:8317", &f.url, |f| &mut f.url).font(form::MONO),
        ));
    }
    let proxied = f.agent == "claude" && !blank(&f.url);
    let saved = "Saved; type a new one to replace it";
    if proxied {
        let hint = if f.had.has_api_key { saved } else { "sk-…" };
        let key = line("key", "Proxy API key", hint, &f.key, |f| &mut f.key).secure();
        body.push(field("Proxy API key", "One of the proxy's client keys (ANTHROPIC_AUTH_TOKEN). It stays on the host.", key));
    }
    let settings = settings_proxy(f);
    if let Some(url) = settings {
        let said = "so its usage is that proxy's Claude accounts' (with CLIProxyAPI's management key).";
        body.push(faint(format!("Its settings.json sends its requests to {url}, {said}")).key("settings-proxy"));
    }
    if proxied || settings.is_some() {
        let key = line("management", "Management key", if f.had.has_management_key { saved } else { "" }, &f.management, |f| &mut f.management).secure();
        body.push(field(
            "Management key (optional)",
            "CLIProxyAPI's management key, to show its Claude accounts' usage with Show usage (needs management.allow-remote: true in its config). It can act as any of those accounts, so it stays on the host.",
            key,
        ));
    }
    let title = if new { format!("Add config on {host}") } else { format!("Edit config on {host}") };
    let does = if new { "Add config" } else { "Save" };
    Sheet { key: "config", title: &title, width: 520.0, body, left: None, does, off: blank(&f.name), act: SAVE, save }.view(s, height)
}

/// The hosts that a login of `host` can go to.
fn targets<'a>(s: &'a State, host: &str) -> Vec<&'a Host> {
    s.board.hosts.iter().filter(|h| can_run_agents(h) && h.id != host).collect()
}

pub fn begin_copy(s: &mut State, from: &Config) {
    let to = targets(s, &from.host_id).first().map_or_else(String::new, |h| h.id.clone());
    s.settings.config.copy = Copy { from: from.clone(), to, dir: TextEdit::new(dir(from)), ..Copy::default() };
    s.settings.acts.remove(COPY);
    open(s, Dialog::CopyLogin);
}

/// The config of the same name that the other host has.
fn there<'a>(s: &'a State, copy: &Copy) -> Option<&'a Config> {
    s.board.configs.iter().find(|c| c.host_id == copy.to && c.name == copy.from.name)
}

fn send(s: &mut State) {
    let copy = &s.settings.config.copy;
    if copy.to.is_empty() || copy.done.is_some() {
        return;
    }
    let mut payload = json!({ "config": copy.from.name, "from_host": copy.from.host_id, "to_host": copy.to, "overwrite": copy.replaces });
    if there(s, copy).is_none() {
        payload["config_dir"] = copy.dir.text.as_str().into();
    }
    let hub = s.board.local_host_id.clone().unwrap_or_default();
    act(s, COPY, &hub, "hub.hosts.copyConfig", payload, |s, answer, _| {
        if let Some(answer) = answer {
            let files = answer["files"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
            s.settings.config.copy.done = Some(files);
        }
    });
}

pub fn copy_view(s: &State, height: f32) -> El {
    let copy = &s.settings.config.copy;
    let from = s.host(&copy.from.host_id).map_or("this host", |h| h.name.as_str());
    let what = if copy.from.agent == "codex" {
        "Copies the Codex login (auth.json), config.toml, AGENTS.md, skills, rules and prompts from"
    } else {
        "Copies the Claude credentials, settings, skills, agents, commands and plugins from"
    };
    let mut body = vec![ui::prose(format!("{what} {}. Session history and caches stay behind.", dir(&copy.from)))];
    let all = targets(s, &copy.from.host_id);
    if all.is_empty() {
        body.push(faint("No other host can take it."));
    } else {
        let lines = all.iter().map(|h| (h.id.clone(), h.name.clone())).collect();
        let select = form::select("config/copy/to", "To host", lines, &copy.to, |s, id| {
            let copy = &mut s.settings.config.copy;
            (copy.to, copy.done, copy.replaces) = (id.to_owned(), None, false);
        });
        body.push(form::field("To host", None, select));
    }
    if let Some(it) = there(s, copy) {
        body.push(ui::prose(format!("Into its existing \"{}\" config at {}.", it.name, dir(it))).key("into"));
        let switch = form::switch("config/copy/replace", "Replace an existing login there", copy.replaces, true);
        body.push(row().key("replace").child(switch.on_press(|s: &mut State| s.settings.config.copy.replaces = !s.settings.config.copy.replaces)));
    } else if !copy.to.is_empty() {
        let field = form::input("config/copy/dir", "Config directory on that host", "", &copy.dir)
            .font(form::MONO)
            .on_edit(|s: &mut State| &mut s.settings.config.copy.dir)
            .on_submit(|s: &mut State, _: &mut Tx| send(s));
        body.push(form::field("Config directory on that host", Some(&format!("A \"{}\" config is created there with this directory.", copy.from.name)), field));
    }
    let title = format!("Copy \"{}\" login from {from}", copy.from.name);
    let Some(done) = &copy.done else {
        return Sheet { key: "config/copy", title: &title, width: 480.0, body, left: None, does: "Copy login", off: copy.to.is_empty(), act: COPY, save: send }
            .view(s, height);
    };
    body.push(text(format!("Copied {}.", done.join(", "))).key("done").role("status").font(type_::SMALL).color(theme::green()).w_full().wrap());
    let foot = row().w_full().child(spacer().key("space")).child(ui::button("config/copy/close", "Close", Kind::Secondary, Look::default()).on_press(close));
    ui::dialog("config/copy", &title, 480.0, body, foot, close)
}

/// What an agent is when it isn't Claude with its own login.
pub fn badge(c: &Config) -> Option<El> {
    let (said, about) = match (proxy(c), c.agent.as_str()) {
        (Some(url), _) => {
            let from = if c.api_url.as_deref().is_some_and(|u| !u.is_empty()) { "" } else { " (set in its settings.json)" };
            ("Proxy", format!("Its agents go through {url}{from}"))
        }
        (None, "codex") => ("Codex", "A Codex login".to_owned()),
        (None, "acp") => ("ACP", format!("An ACP agent: runs {}", command(c))),
        _ => return None,
    };
    Some(ui::tag(said, theme::muted(), theme::raised()).help(about))
}

fn used_by(s: &State, c: &Config) -> Vec<String> {
    s.board.profiles.iter().filter(|p| p.host_id == c.host_id && p.claude_config_ids.contains(&c.id)).map(|p| p.name.clone()).collect()
}

fn remove(s: &mut State, c: &Config) {
    let used = used_by(s, c);
    let used = if used.is_empty() {
        String::new()
    } else {
        format!(" It's taken off {}; their threads that used it switch to the profile's default.", used.join(", "))
    };
    let asked = Confirm {
        title: format!("Delete config {}", c.name),
        body: format!("Delete the config \"{}\"? The directory itself stays.{used}", c.name),
        does: "Delete config",
        host: c.host_id.clone(),
        method: "configs.delete",
        payload: json!({ "id": c.id }),
        then: Box::new(|_, _| {}),
    };
    confirm::ask(s, asked);
}

fn line(s: &State, c: &Config, label: &str) -> El {
    let key = format!("config/{}/{}", c.host_id, c.id);
    let acp = c.agent == "acp";
    let proxied = proxy(c).is_some();
    let toggle = |what: &'static str, label: &str, on: bool, said: &str| {
        let (at, host, id) = (format!("{key}/{what}"), c.host_id.clone(), c.id.clone());
        switched(&format!("{key}/{what}"), label, on, said.to_owned(), move |s| {
            let mut patch = json!({});
            patch[what] = (!on).into();
            change(s, at.clone(), &host, "configs.update", json!({ "id": id, "patch": patch }), &[]);
        })
        .key(what)
    };
    let mut switches = Vec::new();
    if !acp || is_antigravity(c) {
        let said = if proxied {
            "Check the proxy's Claude accounts' plan limits (with its management key) and show what's left in the sidebar, for the profiles that use it."
        } else {
            "Check this login's plan limits and show what's left in the sidebar, for the profiles that use it. Off on new hosts, so copies of a login don't all ask."
        };
        switches.push(toggle("show_usage", "Show usage", c.show_usage, said));
    }
    if !acp && !proxied {
        let none = |u: &huntaway_client::model::Usage| u.error.is_none() && !u.limits.is_empty() && !u.limits.iter().any(|l| l.id == "session");
        let of = s.board.usage.iter().find(|u| u.host_id == c.host_id && u.config_id == c.id);
        let first = if of.is_some_and(none) { "This login's plan has no 5-hour window, so nothing is sent. " } else { "" };
        let said = format!(
            "{first}When this login's 5-hour session window ends, start the next one right away with a one-word prompt (Haiku, or a low-effort Codex turn), so a new window is always running. Only plans with a 5-hour limit are sent anything."
        );
        switches.push(toggle("restart_window", "Restart 5h window", c.restart_window, &said));
    }
    let look = |icon| Look { icon: Some(icon), ..Look::default() };
    let mut right = Vec::new();
    if !acp && !targets(s, &c.host_id).is_empty() {
        let from = c.clone();
        right.push(
            ui::button(format!("{key}/copy"), "Copy login", Kind::Ghost, look(&icons::COPY))
                .help("Copy this login and settings to another host")
                .on_press(move |s: &mut State| begin_copy(s, &from)),
        );
    }
    let (edits, gone) = (c.clone(), c.clone());
    right.push(
        ui::button(format!("{key}/edit"), "Edit", Kind::Ghost, Look::default())
            .on_press(move |s: &mut State, tx: &mut Tx| begin(s, &edits.host_id, Some(&edits), None, None, tx)),
    );
    right.push(ui::icon_button(format!("{key}/delete"), &format!("Delete {}", c.name), &icons::TRASH_2, 28.0).on_press(move |s: &mut State| remove(s, &gone)));
    let used = used_by(s, c);
    let runs = if acp { format!("{} · ", command(c)) } else { String::new() };
    let used = if used.is_empty() { String::new() } else { format!(" · {}", used.join(", ")) };
    let name = row()
        .items_center()
        .gap(8.0)
        .child(text(label.to_owned()).font(type_::NAV).color(theme::fg()))
        .children(badge(c))
        .child(spacer().key("space"))
        .children(right);
    let about = text(format!("{runs}{}{used}", dir(c))).font(type_::SMALL).color(theme::faint()).w_full().wrap();
    let switches = (!switches.is_empty()).then(|| row().key("switches").w_full().flex_wrap().gap(18.0).children(switches));
    col()
        .key(key.clone())
        .role("group")
        .label(format!("{} on {}", c.name, s.host(&c.host_id).map_or("its host", |h| h.name.as_str())))
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(4.0)
        .child(name.w_full())
        .child(about)
        .children(switches)
        .children(refused_in(s, &format!("{key}/")))
}

fn adds(key: &str, host: &str) -> El {
    let host = host.to_owned();
    let look = Look { icon: Some(&icons::PLUS), ..Look::default() };
    ui::button(key.to_owned(), "Add config", Kind::Secondary, look).on_press(move |s: &mut State, tx: &mut Tx| begin(s, &host, None, None, None, tx))
}

/// The hosts that something with the name of others isn't on, each a way to put it there.
pub fn missing(key: &str, hosts: &[&Host], add: impl Fn(&mut State, &str, &mut Tx) + Clone + 'static) -> Option<El> {
    let one = |h: &&Host| {
        let (id, add) = (h.id.clone(), add.clone());
        ui::tap(format!("{key}/on/{}", h.id), format!("Add it on {}", h.name))
            .child(text(h.name.clone()).font(type_::SMALL).color(theme::accent()))
            .on_press(move |s: &mut State, tx: &mut Tx| add(s, &id, tx))
    };
    let said = text("Not set up on:").font(type_::SMALL).color(theme::faint());
    let line = row().key("missing").w_full().flex_wrap().items_center().gap(8.0).px(16.0).py(8.0);
    (!hosts.is_empty()).then(|| line.child(said).children(hosts.iter().map(one)))
}

/// The head of a card of what has one name on several hosts.
pub fn card(key: String, name: &str, lines: Vec<El>) -> El {
    let head = text(name.to_owned()).role("heading").font(TextStyle::new(13.0, 500.0)).color(theme::fg());
    let all = std::iter::once(row().key("name").px(16.0).py(8.0).child(head)).chain(lines).collect();
    boxed(&key, all).role("group").label(name.to_owned())
}

pub fn panel(s: &State) -> El {
    let online: Vec<&Host> = s.board.hosts.iter().filter(|h| can_run_agents(h)).collect();
    let first = online.iter().find(|h| h.local).or(online.first());
    let mut names: Vec<&str> = s.board.configs.iter().map(|c| c.name.as_str()).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    let one = |name: &&str| {
        let all: Vec<&Config> = s.board.configs.iter().filter(|c| c.name == *name).collect();
        let without: Vec<&Host> = online.iter().copied().filter(|h| all.iter().all(|c| c.host_id != h.id)).collect();
        let mut lines: Vec<El> = all.iter().map(|c| line(s, c, s.host(&c.host_id).map_or("?", |h| h.name.as_str()))).collect();
        let named = (*name).to_owned();
        lines.extend(missing(&format!("configs/{name}"), &without, move |s, host, tx| begin(s, host, None, Some(&named), None, tx)));
        card(format!("configs/{name}"), name, lines)
    };
    let mut body: Vec<El> = names.iter().map(one).collect();
    if body.is_empty() {
        body.push(faint("No agent configs yet."));
    }
    let heading = Heading {
        title: "Agent configs",
        about: "The Claude Code, Codex and ACP agent logins on each host, for profiles and projects to pick from.".into(),
        help: Some(
            "A config is a Claude Code, Codex or ACP agent config directory on a host, with its own login, settings and history. A thread's config decides which agent runs it.\nAn ACP agent is one that speaks the Agent Client Protocol: Google's Antigravity CLI (agy acp, for Gemini models) unless its config names another.\nConfigs with the same name on different hosts appear together.",
        ),
        right: first.map(|h| adds("configs/add", &h.id)).into_iter().collect(),
    };
    page(heading, vec![col().key("configs").w_full().gap(12.0).children(body)])
}

/// Those of one host, on its page.
pub fn section(s: &State, h: &Host) -> El {
    let mut lines: Vec<El> = s.board.configs.iter().filter(|c| c.host_id == h.id).map(|c| line(s, c, &c.name)).collect();
    if lines.is_empty() {
        lines.push(faint("No agent configs yet.").px(16.0).py(10.0));
    }
    part("Agent configs on this host", "", vec![adds("host/configs/add", &h.id)], vec![boxed("host-configs", lines)])
}

/// Which configs of `host` a form picks, the first being its default.
pub fn picker(s: &State, key: &str, host: &str, picked: &[String], at: Picked) -> El {
    let all: Vec<&Config> = s.board.configs.iter().filter(|c| c.host_id == host).collect();
    let mut own: Vec<&Config> = picked.iter().filter_map(|id| all.iter().copied().find(|c| c.id == *id)).collect();
    let count = own.len();
    own.extend(all.iter().copied().filter(|c| !picked.contains(&c.id)));
    let one = |(i, c): (usize, &&Config)| {
        let on = i < count;
        let (id, first) = (c.id.clone(), c.id.clone());
        let line = ui::tap(format!("{key}/{}", c.id), named(c)).role("checkbox").a11y_selected(on).w(0.0).grow(1.0).h(30.0).gap(8.0);
        let line = line
            .child(ui::check_mark(on))
            .child(text(c.name.clone()).font(type_::NAV).color(theme::fg()))
            .children(badge(c))
            .child(text(dir(c).to_owned()).font(type_::SMALL).color(theme::faint()).w(0.0).grow(1.0).truncate())
            .on_press(move |s: &mut State| {
                if let Some(all) = at(s) {
                    if on { all.retain(|x| *x != id) } else { all.push(id.clone()) }
                }
            });
        let more = match i {
            0 if count > 1 => Some(text("default").font(type_::FAINT).color(theme::accent())),
            _ if on && i > 0 => {
                Some(ui::button(format!("{key}/{}/first", c.id), "Make default", Kind::Ghost, Look::default()).h(22.0).on_press(move |s: &mut State| {
                    if let Some(all) = at(s) {
                        all.retain(|x| *x != first);
                        all.insert(0, first.clone());
                    }
                }))
            }
            _ => None,
        };
        row().key(c.id.clone()).w_full().items_center().gap(8.0).px(10.0).hover(theme::hover()).child(line).children(more)
    };
    let of = host.to_owned();
    let look = Look { icon: Some(&icons::PLUS), ..Look::default() };
    let new =
        ui::button(format!("{key}/new"), "New config…", Kind::Ghost, look).on_press(move |s: &mut State, tx: &mut Tx| begin(s, &of, None, None, Some(at), tx));
    let shape = col().key(key.to_owned()).role("group").label("Agent configs").w_full().py(4.0).radius(8.0).border(1.0, theme::line());
    shape.children(own.iter().enumerate().map(one)).child(row().key("make").px(4.0).child(new))
}
