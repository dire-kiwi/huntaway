//! The profiles of the board, and the form that one is set up in (`ProfilesPanel` and `ProfileForm` of
//! apps/web/src/components/settings/hosts).

use std::rc::Rc;

use huntaway_client::logic::board::profile_names;
use huntaway_client::logic::configs::named;
use huntaway_client::logic::kanban::can_run_agents;
use huntaway_client::logic::profiles::{STYLES, about, clone_dir, configs_said};
use huntaway_client::logic::sidebar::default_agent_host;
use huntaway_client::logic::tint;
use huntaway_client::model::{Config, Host, Profile, Reviewer};
use rune::{Color, El, TextEdit, Tx, col, row, spacer, text};
use serde::Deserialize;
use serde_json::{Value, json};

use super::configs::{self, card, missing};
use super::{Dialog, Heading, Sheet, act, boxed, change, faint, field, is_open, open, panel as page, part, refused, shut, switched};
use crate::confirm::{self, Confirm};
use crate::form::{At, Named, Offers};
use crate::models::{self, Runs};
use crate::reads::Got;
use crate::reviewers::{self, List};
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons, links};

const SAVE: &str = "profile/save";
/// The hues that are offered for a profile; any other is written.
const TINTS: [(&str, &str); 9] = [
    ("#7c7cf8", "Indigo"),
    ("#a78bfa", "Violet"),
    ("#f472b6", "Pink"),
    ("#f87171", "Red"),
    ("#fb923c", "Orange"),
    ("#fbbf24", "Amber"),
    ("#34d399", "Green"),
    ("#22d3ee", "Cyan"),
    ("#60a5fa", "Blue"),
];

/// A profile that is written.
#[derive(Default)]
pub struct Form {
    host: String,
    had: Option<Profile>,
    /// Its name is given, as it is another host's too.
    fixed: bool,
    name: TextEdit,
    /// The directory of the login that is made for it where its host has none.
    dir: TextEdit,
    configs: Vec<String>,
    model: TextEdit,
    style: Named,
    access: Vec<String>,
    github: String,
    clone_dir: TextEdit,
    asana: bool,
    connects: bool,
    limit_wait: bool,
    limit_switch: bool,
    reviewers: List,
    summarizers: List,
    merge_approval: bool,
    pr_approval: bool,
    telemetry: bool,
    titles: bool,
    assistant_host: String,
    assistant_config: String,
    threads_config: String,
    /// What its assistant runs with, and the agent that was picked for.
    runs: Runs,
    runs_for: Option<String>,
    /// The colour that was picked, if one was.
    tint: Option<TextEdit>,
}

fn form(s: &mut State) -> Option<&mut Form> {
    s.settings.profile.as_mut()
}

fn set(s: &mut State, to: impl FnOnce(&mut Form)) {
    if let Some(f) = form(s) {
        to(f);
    }
}

/// The logins of the form that there are, in its order.
fn own<'a>(s: &'a State, f: &Form) -> Vec<&'a Config> {
    f.configs.iter().filter_map(|id| s.board.configs.iter().find(|c| c.host_id == f.host && c.id == *id)).collect()
}

fn has_configs(s: &State, f: &Form) -> bool {
    s.board.configs.iter().any(|c| c.host_id == f.host)
}

/// The login a thread of the profile starts with: the one picked for it, else the first.
fn starts_with<'a>(own: &[&'a Config], picked: &str) -> Option<&'a Config> {
    own.iter().copied().find(|c| c.id == picked).or(own.first().copied())
}

fn assistants_agent(s: &State, f: &Form) -> Option<String> {
    starts_with(&own(s, f), &f.assistant_config).map(|c| c.agent.clone())
}

/// What the assistant runs with: nothing of what was picked for another agent.
fn runs(s: &State, f: &Form) -> Runs {
    if f.runs_for == assistants_agent(s, f) { f.runs.clone() } else { Runs::default() }
}

fn runs_of(s: &mut State) -> Option<&mut Runs> {
    let now = assistants_agent(s, s.settings.profile.as_ref()?);
    let f = form(s)?;
    if f.runs_for != now {
        (f.runs, f.runs_for) = (Runs::default(), now);
    }
    Some(&mut f.runs)
}

pub fn begin(s: &mut State, host: &str, had: Option<&Profile>, name: Option<&str>, tx: &mut Tx) {
    fill(s, host, had, name);
    tx.focus_when_shown("profile/name", true);
}

/// Opens the form of `had`, or of a new profile on `host`, which has another host's name if it is given one.
pub fn fill(s: &mut State, host: &str, had: Option<&Profile>, name: Option<&str>) {
    let new = Profile { telemetry_titles: true, ..Profile::default() };
    let p = had.unwrap_or(&new);
    let edit = |said: &Option<String>| TextEdit::new(said.as_deref().unwrap_or_default());
    let or = |said: &Option<String>| said.clone().unwrap_or_default();
    let sums = if p.summarizers.is_empty() { vec![Reviewer::default()] } else { p.summarizers.clone() };
    let mut f = Form {
        host: host.to_owned(),
        fixed: name.is_some(),
        name: TextEdit::new(name.unwrap_or(&p.name)),
        dir: TextEdit::new("~/.claude"),
        configs: p.claude_config_ids.clone(),
        model: edit(&p.default_model),
        style: Named::of(p.default_output_style.as_deref().unwrap_or_default()),
        access: p.agent_access.clone(),
        github: or(&p.github_account),
        clone_dir: edit(&p.clone_dir),
        asana: p.asana_enabled != Some(false),
        limit_wait: p.limit_wait,
        limit_switch: p.limit_switch,
        reviewers: List::of(false, &p.reviewers),
        summarizers: List::of(true, &sums),
        merge_approval: p.merge_approval,
        pr_approval: p.require_pr_approval,
        telemetry: p.telemetry,
        titles: p.telemetry_titles,
        assistant_host: or(&p.assistant_host),
        assistant_config: or(&p.assistant_config_id),
        threads_config: or(&p.threads_config_id),
        runs: Runs::of(p.assistant_model.as_deref(), p.assistant_effort.as_deref()),
        had: had.cloned(),
        ..Form::default()
    };
    f.runs_for = assistants_agent(s, &f);
    s.settings.profile = Some(f);
    s.links = links::Ui::default();
    for key in [SAVE, ASANA] {
        s.settings.acts.remove(key);
    }
    open(s, Dialog::Profile);
}

/// Whether its assistant can be put on another host: it is on the board's own, and there is another.
fn places(s: &State, f: &Form) -> bool {
    let others = s.board.hosts.iter().any(|h| !h.local && h.connected);
    s.host(&f.host).is_some_and(|h| h.local) && (others || f.had.as_ref().is_some_and(|p| p.assistant_host.is_some()))
}

/// The colour that was picked, as it is sent: none for the board's own.
fn picked_tint(f: &Form) -> Option<Option<String>> {
    f.tint.as_ref().map(|t| Some(t.text.trim().to_lowercase()).filter(|t| !t.is_empty()))
}

fn is_wrong(f: &Form) -> bool {
    picked_tint(f).flatten().is_some_and(|t| tint::parse(&t).is_none())
}

fn payload(s: &State, f: &Form) -> Value {
    let said = |edit: &TextEdit| Some(edit.text.trim().to_owned()).filter(|t| !t.is_empty());
    let or_none = |id: &str| Some(id.to_owned()).filter(|t| !t.is_empty());
    let mut all = json!({
        "name": f.name.text.trim(), "default_model": said(&f.model), "default_output_style": f.style.value(), "claude_config_ids": f.configs,
        "agent_access": f.access, "github_account": or_none(&f.github), "clone_dir": said(&f.clone_dir), "asana_enabled": f.asana,
        "limit_wait": f.limit_wait, "limit_switch": f.limit_switch, "reviewers": f.reviewers.value(), "summarizers": f.summarizers.value(),
        "merge_approval": f.merge_approval, "require_pr_approval": f.pr_approval,
    });
    let mut put = |key: &str, to: Value| all[key] = to;
    if let Some(tint) = picked_tint(f) {
        put("tint", tint.into());
    }
    if places(s, f) {
        put("assistant_host", or_none(&f.assistant_host).into());
    }
    if has_configs(s, f) {
        let own = own(s, f);
        let of = |id: &str| -> Value { own.iter().find(|c| c.id == id).map(|c| c.id.clone()).into() };
        let runs = runs(s, f);
        put("claude_config_ids", own.iter().map(|c| c.id.as_str()).collect());
        put("assistant_config_id", of(&f.assistant_config));
        put("assistant_model", runs.model.value().into());
        put("assistant_effort", runs.effort().into());
        put("threads_config_id", of(&f.threads_config));
    }
    if f.had.is_some() {
        put("telemetry", f.telemetry.into());
        put("telemetry_titles", f.titles.into());
    }
    all
}

fn save(s: &mut State) {
    let Some(f) = s.settings.profile.as_ref().filter(|f| !f.name.text.trim().is_empty() && !is_wrong(f)) else { return };
    let host = f.host.clone();
    if f.had.is_none() && !has_configs(s, f) && f.configs.is_empty() {
        // Its host has no login yet: one is made for it first.
        let config = json!({ "name": f.name.text.trim(), "config_dir": f.dir.text.trim() });
        act(s, SAVE, &host, "configs.create", json!({ "config": config }), |s, answer, _| {
            if let Some(id) = answer.as_ref().and_then(|a| a["id"].as_str()) {
                set(s, |f| f.configs = vec![id.to_owned()]);
                send(s);
            }
        });
    } else {
        send(s);
    }
}

fn send(s: &mut State) {
    let Some(f) = s.settings.profile.as_ref() else { return };
    let (host, all) = (f.host.clone(), payload(s, f));
    let (method, payload) = match &f.had {
        Some(p) => ("profiles.update", json!({ "id": p.id, "patch": all })),
        None => ("profiles.create", json!({ "profile": all })),
    };
    act(s, SAVE, &host, method, payload, |s, answer, _| {
        if answer.is_some() {
            shut(s, &Dialog::Profile);
            s.settings.profile = None;
        }
    });
}

/// The colour that the board has on: the shown profile's, or the one that is being picked.
pub fn tint(s: &State) -> Option<u32> {
    let picks = s.settings.profile.as_ref().filter(|_| is_open(s, &Dialog::Profile));
    if let Some(picked) = picks.and_then(picked_tint) {
        return tint::parse(&picked?);
    }
    tint::of_profile(&s.board.profiles, s.profile()?, s.board.local_host_id.as_deref())
}

fn group(title: &str, said: Option<&'static str>, body: Vec<El>) -> El {
    let title_line = row().items_center().gap(6.0).child(form::section_title(title)).children(said.map(|said| super::help(title, said)));
    form::section(&format!("group/{title}")).gap(12.0).child(title_line).children(body)
}

fn tint_field(f: &Form) -> El {
    let saved = f.had.as_ref().and_then(|p| p.tint.clone()).unwrap_or_default();
    let own = TextEdit::new(&saved);
    let shown = f.tint.as_ref().unwrap_or(&own);
    let now = shown.text.trim().to_lowercase();
    let swatch = |(hex, name): (&'static str, &'static str)| {
        let on = now == hex;
        let ink = tint::parse(hex).map_or(Color::TRANSPARENT, Color::srgb);
        ui::tap(format!("profile/tint/{name}"), name)
            .role("radio")
            .a11y_selected(on)
            .center()
            .size(24.0, 24.0)
            .radius(12.0)
            .border(2.0, if on { theme::fg() } else { Color::TRANSPARENT })
            .help(name)
            .child(ui::dot(16.0, ink))
            .on_press(move |s: &mut State| set(s, |f| f.tint = Some(TextEdit::new(hex))))
    };
    let field = form::input("profile/tint", "Tint colour", "#rrggbb", shown)
        .font(form::MONO)
        .w(92.0)
        .on_edit_opt(move |s: &mut State| Some(form(s)?.tint.get_or_insert_with(|| TextEdit::new(&saved))));
    let look = Look { disabled: now.is_empty(), ..Look::default() };
    let reset = ui::button("profile/tint/reset", "Stock theme", Kind::Ghost, look)
        .help("Reset to the stock theme")
        .on_press(|s: &mut State| set(s, |f| f.tint = Some(TextEdit::default())));
    let swatches = row().key("swatches").role("radiogroup").label("Tint colours").gap(2.0).children(TINTS.map(swatch));
    let line = row().w_full().flex_wrap().items_center().gap(8.0).child(swatches).child(field).child(reset);
    let wrong = is_wrong(f).then(|| ui::error_text("A colour is written as #rrggbb.").key("wrong"));
    let said = "The board takes on this colour's hue while this profile is the one in the sidebar, in every browser and app.";
    super::field("Theme tint", said, col().w_full().gap(4.0).child(line).children(wrong))
}

/// The style its agents write in: one of Claude Code's, or one by its name.
pub fn style_field(key: &str, now: &Named, none: &str, at: At<Named>) -> El {
    let lines = STYLES.iter().map(|(name, about)| ((*name).to_owned(), format!("{name}: {about}"))).collect();
    form::named(Offers { key, label: "Output style", lines, none: none.to_owned(), other: "A style of yours…", hint: "its name" }, now, at)
}

fn agents(s: &State, f: &Form) -> Vec<El> {
    let mut body = Vec::new();
    let pick = has_configs(s, f);
    if pick {
        let picker = configs::picker(s, "profile/configs", &f.host, &f.configs, |s| form(s).map(|f| &mut f.configs));
        body.push(field(
            "Agent configs",
            "The ones its agents can use; projects can pick their own. With more than one, new tasks ask which, starting with the default.",
            picker,
        ));
    } else {
        let dir = form::input("profile/dir", "Claude config directory", "", &f.dir).font(form::MONO).on_edit_opt(|s: &mut State| form(s).map(|f| &mut f.dir));
        body.push(field(
            "Claude config directory",
            "On that host. Saved as a Claude config named after the profile, and passed as CLAUDE_CONFIG_DIR, so it has its own login, settings and history.",
            dir,
        ));
    }
    let model = form::input("profile/model", "Default model", "claude default", &f.model).on_edit_opt(|s: &mut State| form(s).map(|f| &mut f.model));
    let style = style_field("profile/style", &f.style, "Claude Code's settings", Rc::new(|s| form(s).map(|f| &mut f.style)));
    body.push(field("Default model", "The model its agents run, unless a project or a thread has its own. Blank follows the host's agent defaults.", model));
    body.push(field(
        "Output style",
        "How its Claude agents write their replies (Claude Code's /output-style: Explanatory, Learning, or a style of yours), unless a project has its own or a task picks one with /output-style. Review threads keep Claude Code's. Blank follows Claude Code's settings. Codex has no output styles.",
        style,
    ));
    let own = own(s, f);
    if pick && !own.is_empty() {
        let threads = |key: &str, label: &str, now: &str, to: fn(&mut Form) -> &mut String| {
            let first = (String::new(), format!("Default ({})", named(own[0])));
            let lines = std::iter::once(first).chain(own.iter().map(|c| (c.id.clone(), named(c)))).collect();
            let now = if own.iter().any(|c| c.id == now) { now } else { "" };
            form::select(key, label, lines, now, move |s, id| set(s, |f| id.clone_into(to(f)))).w_full()
        };
        let host = s.host(&f.host).map(|h| &h.settings);
        let now = runs(s, f);
        let inherits = [Some(f.model.text.trim()), host.and_then(|h| h.default_model.as_deref())];
        let default = host.and_then(|h| h.default_effort.as_deref());
        let config = starts_with(&own, &f.assistant_config);
        let [model, effort] = models::fields(s, "profile/assistant", config, &now, &inherits, default, Rc::new(runs_of));
        let half = |el: El| col().w(0.0).grow(1.0).child(el);
        let both = col()
            .w_full()
            .gap(6.0)
            .child(threads("profile/assistant", "Assistant agent", &f.assistant_config, |f| &mut f.assistant_config))
            .child(row().key("runs").w_full().gap(6.0).child(half(model)).child(half(effort)));
        body.push(field("Assistant agent", "The config the assistant and its routines start a conversation with (Claude Code, Codex or an ACP agent), and the model and effort for that agent. A thread that has started keeps its agent until you send /new in it.", both));
        let pens = threads("profile/threads", "Threads agent", &f.threads_config, |f| &mut f.threads_config);
        body.push(field("Threads agent", "The config the pens thread and each pen's own thread start a conversation with. A thread that has started keeps its agent until you send /new in it.", pens));
    }
    let wait = switched(
        "profile/wait",
        "Wait for the limit to reset, then carry on",
        f.limit_wait,
        "A task whose agent runs out waits in In progress until the limit resets and then carries on, and a task started on a config that's out waits for it too. Off, it needs your attention, and offers to carry on once the limit resets.",
        |s| set(s, |f| f.limit_wait = !f.limit_wait),
    );
    let switch = switched(
        "profile/switch",
        "Start new tasks on the next config with room",
        f.limit_switch,
        "A task that hasn't started yet starts on the next of its configs (of the same agent) that isn't out, instead of its own.",
        |s| set(s, |f| f.limit_switch = !f.limit_switch),
    );
    body.push(form::field("When a config runs out of usage", None, col().gap(4.0).child(wait).child(switch)));
    body
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Account {
    account: String,
    host: String,
    active: bool,
    ok: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Accounts {
    accounts: Vec<Account>,
    error: Option<String>,
}

/// The accounts that a host's gh is signed in to. `inherit` says what is used when none is picked, by gh's own.
pub fn github_field(s: &State, key: &str, host: &str, now: &str, inherit: impl Fn(Option<&str>) -> String, then: impl Fn(&mut State, &str) + 'static) -> El {
    let got = s.read_as::<Accounts>(host, "profiles.githubAccounts", Value::Null, None);
    let (all, error) = match &got {
        Got::Asking => (&[][..], None),
        Got::Refused(why) => (&[][..], Some(why.as_str())),
        Got::Is(it) => (it.accounts.as_slice(), it.error.as_deref()),
    };
    let active = all.iter().find(|a| a.active && a.host == "github.com").or_else(|| all.iter().find(|a| a.active));
    let mut lines = vec![(String::new(), inherit(active.map(|a| a.account.as_str())))];
    lines.extend(all.iter().map(|a| (a.account.clone(), format!("{}{}", a.account, if a.ok { "" } else { " (login not working)" }))));
    if !now.is_empty() && !all.iter().any(|a| a.account == now) {
        let gone = if matches!(got, Got::Asking) { "" } else { " (not signed in to gh)" };
        lines.push((now.to_owned(), format!("{now}{gone}")));
    }
    let none = matches!(&got, Got::Is(it) if it.accounts.is_empty() && it.error.is_none());
    let note = match error {
        Some(why) => Some(ui::error_text(&format!("Couldn't list gh's accounts: {why}")).key("why")),
        None => none.then(|| faint("gh isn't signed in to any accounts on this host (gh auth login).").key("none")),
    };
    col().w_full().gap(4.0).child(form::select(key, "GitHub account", lines, now, then).w_full()).children(note)
}

const ASANA: &str = "profile/asana/drop";

/// The Asana account of a profile there is.
fn asana(s: &State, f: &Form, p: &Profile) -> El {
    let said = |words: String| text(words).font(type_::NAV).color(theme::muted());
    let live = s.board.profiles.iter().find(|x| x.host_id == p.host_id && x.id == p.id).unwrap_or(p);
    if let Some(user) = &live.asana_user {
        let (host, id) = (p.host_id.clone(), p.id.clone());
        let off = ui::icon_button("profile/asana/off", "Disconnect from Asana", &icons::X, 24.0)
            .on_press(move |s: &mut State| change(s, ASANA, &host, "profiles.update", json!({ "id": id, "patch": { "asana_token": null } }), &[]));
        let line = row().items_center().gap(6.0).child(rune::icon(&icons::ASANA, 12.0)).child(said(format!("Connected as {user}"))).child(off);
        return col().key("asana").w_full().child(line).children(refused(s, ASANA));
    }
    if f.connects {
        let (body, go) = links::connecting(s, &links::Of::Profile { host: p.host_id.clone(), id: p.id.clone() }, live, false);
        let foot = row().key("foot").w_full().child(spacer().key("space")).children(go);
        return form::section("asana").children(body).child(foot);
    }
    let link = ui::button("profile/asana/connect", "Connect…", Kind::Secondary, Look::default()).on_press(|s: &mut State, tx: &mut Tx| {
        set(s, |f| f.connects = true);
        tx.focus_when_shown("asana/token", true);
    });
    row().key("asana").items_center().gap(8.0).child(said("Not connected.".into())).child(link)
}

fn github_and_asana(s: &State, f: &Form) -> Vec<El> {
    let inherit = |active: Option<&str>| active.map_or_else(|| "gh's active account".to_owned(), |a| format!("gh's active account ({a})"));
    let account = github_field(s, "profile/github", &f.host, &f.github, inherit, |s, id| set(s, |f| id.clone_into(&mut f.github)));
    let folder = form::input("profile/clones", "Clone folder", &clone_dir(&f.name.text), &f.clone_dir)
        .font(form::MONO)
        .on_edit_opt(|s: &mut State| form(s).map(|f| &mut f.clone_dir));
    let on = switched(
        "profile/asana",
        "Link tasks to Asana tasks",
        f.asana,
        "Finds the Asana tasks you link tasks to, with a personal access token kept on this host. Off, the board leaves Asana out of this profile's tasks; a token it has is kept for when it's turned on again.",
        |s| set(s, |f| f.asana = !f.asana),
    );
    let more = f.asana.then(|| match &f.had {
        Some(p) => asana(s, f, p),
        None => faint("Connect it with a personal access token once the profile is created.").key("asana"),
    });
    vec![
        field(
            "GitHub account",
            "The account its agents act as on GitHub through their gh tools (pull requests, issues, the API, pushes over HTTPS), from gh's logins on this host. Projects can pick their own.",
            account,
        ),
        field("Clone folder", "Where Add project's GitHub tab clones repositories on this host, each into a folder named after it.", folder),
        col().key("links").w_full().gap(6.0).child(on).children(more),
    ]
}

fn review(s: &State, f: &Form) -> Vec<El> {
    let configs: Vec<&Config> = s.board.configs.iter().filter(|c| c.host_id == f.host).collect();
    let extras = reviewers::extras(s, &f.host, None, None);
    let inherits = [Some(f.model.text.trim())];
    let place = |key, list| reviewers::Place { key, host: &f.host, configs: &configs, inherits: &inherits, extras: extras.as_ref(), list };
    let reviews = place("profile/reviewers", |s| form(s).map(|f| &mut f.reviewers)).view(s, &f.reviewers);
    let sums = place("profile/summarizers", |s| form(s).map(|f| &mut f.summarizers)).view(s, &f.summarizers);
    vec![
        field("Reviewers", "Who reviews the tasks of its projects, each in a thread of its own.", reviews),
        field(
            "Summarizers",
            "Who summarises a task's changes once its review passes, each in a thread of its own. Give them different skills or prompts to compare which summarises best; a quick, cheap model is usually enough.",
            sums,
        ),
        switched(
            "profile/merge",
            "Approve each merge first",
            f.merge_approval,
            "A task moved to Ready for merge has its agent summarize what will be merged, and merges only once you approve it in its thread. Off, its agent merges without asking you first.",
            |s| set(s, |f| f.merge_approval = !f.merge_approval),
        ),
        switched(
            "profile/pr",
            "Require GitHub approval before Ready for merge",
            f.pr_approval,
            "A task can only be moved to Ready for merge once its pull request has an approving review on GitHub.",
            |s| set(s, |f| f.pr_approval = !f.pr_approval),
        ),
    ]
}

fn access(s: &State, f: &Form) -> Vec<El> {
    let all = f.access.iter().any(|a| a == "*");
    let mut names: Vec<&str> = profile_names(&s.board.profiles);
    names.extend(f.access.iter().map(String::as_str).filter(|n| !names.contains(n)).collect::<Vec<_>>());
    names.retain(|n| *n != f.name.text.trim() && *n != "*");
    let one = |name: &&str| {
        let (on, of) = (f.access.iter().any(|a| a == name), (*name).to_owned());
        ui::check_box(format!("profile/access/{name}"), name, all || on).h(24.0).disabled(all).on_press(move |s: &mut State| {
            set(s, |f| if on { f.access.retain(|a| *a != of) } else { f.access.push(of.clone()) });
        })
    };
    let every = ui::check_box("profile/access/*", "Every profile, including ones added later", all)
        .h(24.0)
        .on_press(move |s: &mut State| set(s, |f| f.access = if all { Vec::new() } else { vec!["*".into()] }));
    let picker = col().w_full().children(names.iter().map(one)).child(every);
    let mut body = vec![field(
        "Agents from other profiles",
        "Agents in these profiles can list, read, create and change this profile's projects and tasks with their board tools. Tasks they create here run with this profile's agent configs.",
        picker,
    )];
    if places(s, f) {
        let own = s.host(&f.host).map_or_else(String::new, |h| format!(" ({})", h.name));
        let mut lines = vec![(String::new(), format!("This host{own}"))];
        lines.extend(s.board.hosts.iter().filter(|h| !h.local && h.connected).map(|h| (h.id.clone(), h.name.clone())));
        if !lines.iter().any(|(id, _)| *id == f.assistant_host) {
            let gone = s.host(&f.assistant_host).map_or_else(|| "A host that's gone".to_owned(), |h| format!("{} (offline)", h.name));
            lines.push((f.assistant_host.clone(), gone));
        }
        let select =
            form::select("profile/assistant-host", "Assistant host", lines, &f.assistant_host, |s, id| set(s, |f| id.clone_into(&mut f.assistant_host)));
        body.push(field("Assistant host", "Where the profile's assistant runs: another machine linked over SSH keeps its credentials, and its agents, off this one. That host needs a profile of the same name.\nLet its agents use this board in Settings → Hosts, so it can create and message tasks here. Its routines are that host's too: those made on this one don't run while it's there.", select.w_full()));
    }
    if f.had.is_some() {
        body.push(switched("profile/telemetry", "Send this profile's tasks to telemetry", f.telemetry, "Its tasks' runs, costs, prompts, reviews and merges go to the ClickHouse set up in the host's Telemetry settings, if it has one: ids, keys, models, tools, counts and times, never prompts, messages, tool input or output, or diffs. Off, nothing about its tasks is sent.", |s| set(s, |f| f.telemetry = !f.telemetry)));
        body.extend(f.telemetry.then(|| {
            row()
                .key("titles")
                .child(form::switch("profile/titles", "Include task titles", f.titles, true).on_press(|s: &mut State| set(s, |f| f.titles = !f.titles)))
        }));
    }
    body
}

pub fn form_view(s: &State, height: f32) -> El {
    let blank = Form::default();
    let f = s.settings.profile.as_ref().unwrap_or(&blank);
    let hosts: Vec<&Host> = s.board.hosts.iter().filter(|h| can_run_agents(h)).collect();
    let mut body = Vec::new();
    if f.had.is_none() && hosts.len() > 1 {
        let lines = hosts.iter().map(|h| (h.id.clone(), format!("{}{}", h.name, if h.local { " (this host)" } else { "" }))).collect();
        // Another host has other logins and accounts.
        let select = form::select("profile/host", "Host", lines, &f.host, |s, id| {
            set(s, |f| {
                (f.host, f.configs, f.github, f.reviewers, f.summarizers) =
                    (id.to_owned(), Vec::new(), String::new(), List::of(false, &[]), List::of(true, &[]))
            });
        });
        body.push(form::field("Host", None, select.w_full()));
    }
    let name = form::input("profile/name", "Name", "work / personal", &f.name).disabled(f.fixed).on_edit_opt(|s: &mut State| form(s).map(|f| &mut f.name));
    body.push(form::field("Name", None, name));
    body.push(tint_field(f));
    body.push(group("Agents", None, agents(s, f)));
    body.push(group("GitHub and Asana", None, github_and_asana(s, f)));
    let own = "What its projects do, unless a project chooses its own in its Review and Pull requests settings.";
    body.push(group("Review and merging", Some(own), review(s, f)));
    body.push(group("Access", None, access(s, f)));
    let host = s.host(&f.host).map_or("this host", |h| h.name.as_str());
    let (title, does) = if f.had.is_some() { (format!("Edit profile on {host}"), "Save") } else { ("Add profile".to_owned(), "Create profile") };
    let off = f.name.text.trim().is_empty() || is_wrong(f);
    Sheet { key: "profile", title: &title, width: 640.0, body, left: None, does, off, act: SAVE, save }.view(s, height)
}

fn remove(s: &mut State, p: &Profile) {
    let host = s.host(&p.host_id).map_or_else(|| "its host".to_owned(), |h| h.name.clone());
    let asked = Confirm {
        title: format!("Delete profile {}", p.name),
        body: format!("Delete profile \"{}\" on {host}, with all its projects and tasks there?", p.name),
        does: "Delete profile",
        host: p.host_id.clone(),
        method: "profiles.delete",
        payload: json!({ "id": p.id }),
        then: Box::new(|_, _| {}),
    };
    confirm::ask(s, asked);
}

fn line(p: &Profile, label: &str, said: String, signs: bool) -> El {
    let key = format!("profile/{}/{}", p.host_id, p.id);
    let (of, edits, gone) = (Dialog::SignIns { host: p.host_id.clone(), profile: p.id.clone() }, p.clone(), p.clone());
    let look = Look { icon: Some(&icons::KEY_ROUND), ..Look::default() };
    let sites = signs.then(|| {
        ui::button(format!("{key}/sites"), "Site sign-ins", Kind::Ghost, look)
            .help("Usernames and passwords the board types into sites in a Space")
            .on_press(move |s: &mut State| open(s, of.clone()))
    });
    let edit = ui::button(format!("{key}/edit"), "Edit", Kind::Ghost, Look::default())
        .on_press(move |s: &mut State, tx: &mut Tx| begin(s, &edits.host_id, Some(&edits), None, tx));
    let delete = ui::icon_button(format!("{key}/delete"), &format!("Delete {}", p.name), &icons::TRASH_2, 28.0).on_press(move |s: &mut State| remove(s, &gone));
    let right = sites.into_iter().chain([edit, delete]).collect();
    super::entry_line(key.clone(), text(label.to_owned()).font(type_::NAV).color(theme::fg()), Some(faint(said)), right)
}

pub fn panel(s: &State) -> El {
    let online: Vec<&Host> = s.board.hosts.iter().filter(|h| can_run_agents(h)).collect();
    let one = |name: &&str| {
        let all: Vec<&Profile> = s.board.profiles.iter().filter(|p| p.name == *name).collect();
        let without: Vec<&Host> = online.iter().copied().filter(|h| all.iter().all(|p| p.host_id != h.id)).collect();
        let host = |p: &Profile| s.host(&p.host_id).map_or_else(|| "?".to_owned(), |h| h.name.clone());
        let mut lines: Vec<El> = all.iter().map(|p| line(p, &host(p), about(&s.board.configs, &s.board.hosts, p), true)).collect();
        let named = (*name).to_owned();
        lines.extend(missing(&format!("profiles/{name}"), &without, move |s, host, tx| begin(s, host, None, Some(&named), tx)));
        card(format!("profiles/{name}"), name, lines)
    };
    let cards: Vec<El> = profile_names(&s.board.profiles).iter().map(one).collect();
    let heading = Heading {
        title: "Profiles",
        about: "A board of its own for each kind of work (work, personal), with its own projects and agent settings.".into(),
        help: Some(
            "Profiles are set up on each host and appear together by name. Each picks which of its host's agent configs (Claude Code, Codex or an ACP agent) its agents use; with more than one, new tasks ask which.",
        ),
        right: vec![adds("profiles/add", default_agent_host(&s.board.hosts).map(|h| h.id.as_str()))],
    };
    page(heading, vec![col().key("profiles").w_full().gap(12.0).children(cards)])
}

fn adds(key: &str, host: Option<&str>) -> El {
    let look = Look { icon: Some(&icons::PLUS), disabled: host.is_none(), ..Look::default() };
    let host = host.unwrap_or_default().to_owned();
    ui::button(key.to_owned(), "Add profile", Kind::Secondary, look).on_press(move |s: &mut State, tx: &mut Tx| begin(s, &host, None, None, tx))
}

/// Those of one host, on its page.
pub fn section(s: &State, h: &Host) -> El {
    let said = |p: &Profile| {
        let model = p.default_model.as_ref().map_or_else(String::new, |m| format!(" · {m}"));
        format!("{}{model}", configs_said(&s.board.configs, p))
    };
    let mut lines: Vec<El> = s.board.profiles.iter().filter(|p| p.host_id == h.id).map(|p| line(p, &p.name, said(p), false)).collect();
    if lines.is_empty() {
        lines.push(faint("No profiles yet.").px(16.0).py(10.0));
    }
    part("Profiles on this host", "", vec![adds("host/profiles/add", Some(&h.id))], vec![boxed("host-profiles", lines)])
}
