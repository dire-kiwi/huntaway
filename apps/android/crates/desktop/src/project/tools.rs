//! The skills and MCP servers of a project's agents: its own, its host's, and those its agents have from elsewhere
//! (`ProjectAgentTools` of apps/web/src/components/settings/AgentTools.tsx).

use std::collections::HashMap;

use huntaway_client::logic::kanban::time_ago;
use huntaway_client::logic::toolbox::{OfProject, Other, Server, Skill, Tool};
use huntaway_client::model::Project;
use rune::{El, TextEdit, Tx, col, row, spacer, text};
use serde_json::{Value, json};

use super::State;
use crate::reads::Got;
use crate::settings::tools::{Line, Owner, READS, allows, begin_server, begin_skill, edits};
use crate::settings::{boxed, change, faint, help, refused_in};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{action, form, icons};

const LIST: &str = "agentTools.project";
/// A longer list has a filter.
const FEW: usize = 10;

/// Those of one kind that a project's agents have from elsewhere.
#[derive(Default)]
struct Others {
    open: bool,
    filter: TextEdit,
    name: TextEdit,
    /// The names that are off, as they were last set: what the host is to have once it has answered.
    off: Option<Vec<String>>,
    saving: action::Action,
}

#[derive(Default)]
pub struct Ui {
    others: HashMap<bool, Others>,
}

/// Of the servers, else of the skills.
fn others(s: &mut State, servers: bool) -> &mut Others {
    s.project_page.tools.others.entry(servers).or_default()
}

fn read(s: &State, p: &Project) -> Got<OfProject> {
    s.read_as(&p.host_id, LIST, json!({ "project_id": p.id }), None)
}

/// Turns one off or on again by its name. While one is saved the rest wait, and go together after it.
fn turn(s: &mut State, host: &str, id: &str, servers: bool, had: &[String], name: &str, on: bool) {
    let it = others(s, servers);
    let off = it.off.get_or_insert_with(|| had.to_vec());
    off.retain(|n| n != name);
    if !on {
        off.push(name.to_owned());
    }
    if !it.saving.busy() {
        send(s, host.to_owned(), id.to_owned(), servers);
    }
}

fn send(s: &mut State, host: String, id: String, servers: bool) {
    let Some(off) = others(s, servers).off.clone() else { return };
    let mut patch = json!({});
    patch[if servers { "disabled_mcp_servers" } else { "disabled_skills" }] = json!(off);
    let payload = json!({ "project_id": id, "patch": patch });
    let of = s.project_page.of.clone();
    let to = host.clone();
    action::run(
        s,
        &to,
        "agentTools.updateProject",
        payload,
        move |s| &mut others(s, servers).saving,
        move |s, answer, _| {
            if s.project_page.of != of {
                return;
            }
            if answer.is_some() && others(s, servers).off.as_ref() != Some(&off) {
                return send(s, host, id, servers);
            }
            others(s, servers).off = None;
            s.reread(&[LIST]);
        },
    );
}

struct Panel<'a> {
    s: &'a State,
    p: &'a Project,
    of: Owner,
    tools: &'a OfProject,
}

impl Panel<'_> {
    /// One of the project's own.
    fn own(&self, it: Result<&Skill, &Server>) -> El {
        let (id, name, on) = match it {
            Ok(k) => (&k.id, &k.name, k.enabled),
            Err(k) => (&k.id, &k.name, k.enabled),
        };
        let key = format!("tool/{id}");
        let (at, of, to, server) = (format!("{key}/on"), self.of.clone(), id.clone(), it.is_err());
        let toggle = form::switch(at.clone(), &format!("{name} is on"), on, false).on_press(move |s: &mut State| {
            let (method, what) = if server { ("agentTools.updateServer", "server") } else { ("agentTools.updateSkill", "skill") };
            let mut payload = json!({ "project_id": of.project, "id": to });
            payload[what] = json!({ "enabled": !on });
            change(s, at.clone(), &of.host, method, payload, READS);
        });
        let allow = it.err().map(|k| allows(&self.of, &key, k));
        let right = allow.into_iter().chain(edits(&self.of, &key, it)).collect();
        let line = Line { key: id.clone(), lead: Some(toggle), muted: !on, right, foot: refused_in(self.s, &format!("{key}/")) };
        match it {
            Ok(k) => line.view(k),
            Err(k) => line.view(k),
        }
    }

    /// One of the host's: as the project's profile has it, unless the project says.
    fn shared(&self, it: Result<&Skill, &Server>, replaced: bool) -> El {
        let (id, name, about) = match it {
            Ok(k) => (&k.id, &k.name, k.about()),
            Err(k) => (&k.id, &k.name, k.about()),
        };
        let theirs = self.tools.profile_switches.get(id).copied().unwrap_or_default();
        let own = self.tools.project_switches.get(id).copied();
        let on = own.unwrap_or(theirs) && !replaced;
        let key = format!("shared/{id}");
        let lines =
            vec![(String::new(), format!("Profile default ({})", if theirs { "on" } else { "off" })), ("on".into(), "On".into()), ("off".into(), "Off".into())];
        let now = own.map_or("", |on| if on { "on" } else { "off" });
        let (at, host, project, item) = (key.clone(), self.p.host_id.clone(), self.p.id.clone(), id.clone());
        let select = form::select(&format!("{key}/on"), &format!("Whether {name} is on"), lines, now, move |s, to| {
            let to = if to.is_empty() { Value::Null } else { (to == "on").into() };
            change(s, at.clone(), &host, "agentTools.setSwitch", json!({ "scope": "project", "scope_id": project, "item_id": item, "enabled": to }), READS);
        });
        let from = it.ok().and_then(|k| {
            let source = k.source_id.as_ref().and_then(|of| self.tools.skill_sources.iter().find(|src| src.id == *of)).map(|src| src.name.as_str());
            source.or(k.builtin.then_some("built in"))
        });
        let from = from.filter(|_| !replaced).map(|from| ui::tag(from, theme::muted(), theme::raised()).key("from"));
        let about = if replaced { "Replaced by this project's own, while that's on".to_owned() } else { about };
        let about = text(about).key("about").font(type_::SMALL).color(theme::faint()).w(0.0).grow(1.0).truncate();
        let words = col()
            .w(0.0)
            .grow(1.0)
            .gap(1.0)
            .child(text(name.clone()).font(type_::NAV).color(if on { theme::fg() } else { theme::muted() }).w_full().truncate())
            .child(row().w_full().items_center().gap(6.0).children(from).child(about));
        let line = row().w_full().items_center().gap(10.0).child(words).child(select.w(170.0));
        col().key(id.clone()).role("group").label(name.clone()).w_full().px(16.0).py(8.0).gap(4.0).child(line).children(refused_in(self.s, &key))
    }

    fn others(&self, servers: bool) -> El {
        let none = Others::default();
        let ui = self.s.project_page.tools.others.get(&servers).unwrap_or(&none);
        let had = if servers { &self.tools.disabled_mcp_servers } else { &self.tools.disabled_skills };
        let now = ui.off.as_ref().unwrap_or(had);
        let all: Vec<Other> = {
            let mut tools = self.tools.clone();
            *(if servers { &mut tools.disabled_mcp_servers } else { &mut tools.disabled_skills }) = now.clone();
            tools.others(servers)
        };
        let (what, key) = if servers { ("Servers", "others/servers") } else { ("Skills", "others/skills") };
        let off = all.iter().filter(|o| !o.on).count();
        let count = match (all.len(), off) {
            (0, _) => "none seen yet".to_owned(),
            (n, 0) => format!("{n} on"),
            (n, off) => format!("{} on, {off} off", n - off),
        };
        let title = format!("{what} from Claude configs, plugins and the repository");
        let fold = ui::tap(format!("{key}/fold"), title.clone())
            .expanded(ui.open)
            .gap(6.0)
            .child(ui::icon(if ui.open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 13.0, theme::faint()))
            .child(text(title).font(type_::SMALL).color(theme::muted()))
            .child(text(count).font(type_::SMALL).color(theme::faint()))
            .on_press(move |s: &mut State| {
                let it = others(s, servers);
                it.open = !it.open;
            });
        let whole = col().key(key).w_full().gap(8.0).child(fold);
        if !ui.open {
            return whole;
        }
        let filter = (all.len() > FEW)
            .then(|| form::input(format!("{key}/filter"), "Filter", "Filter", &ui.filter).on_edit(move |s: &mut State| &mut others(s, servers).filter));
        let wanted = ui.filter.text.to_lowercase();
        let host = (self.p.host_id.clone(), self.p.id.clone(), had.clone());
        let line = |o: &Other| {
            let ((host, id, had), name, on) = (host.clone(), o.name.clone(), o.on);
            let ink = if on { theme::fg() } else { theme::faint() };
            let toggle =
                form::switch(format!("{key}/on/{name}"), &name, on, false).on_press(move |s: &mut State| turn(s, &host, &id, servers, &had, &name, !on));
            let more = (!o.more.is_empty()).then(|| text(o.more.clone()).key("more").font(type_::SMALL).color(theme::faint()).truncate());
            let said = text(o.name.clone()).font(form::MONO).color(ink).w(0.0).grow(1.0).truncate();
            row().key(o.name.clone()).w_full().items_center().gap(8.0).child(toggle).child(said).children(more)
        };
        let shown: Vec<El> = all.iter().filter(|o| all.len() <= FEW || o.name.to_lowercase().contains(&wanted)).map(line).collect();
        let list = (!shown.is_empty()).then(|| col().key("list").w_full().gap(4.0).children(shown));
        let (host, id, had) = host;
        let (h, i, d) = (host.clone(), id.clone(), had.clone());
        let add = move |s: &mut State, host: &str, id: &str, had: &[String]| {
            let name = std::mem::take(&mut others(s, servers).name).text.trim().to_owned();
            if !name.is_empty() {
                turn(s, host, id, servers, had, &name, false);
            }
        };
        let field = form::input(format!("{key}/name"), "Turn off another by name", if servers { "claude.ai Gmail" } else { "pdf" }, &ui.name)
            .font(form::MONO)
            .on_edit(move |s: &mut State| &mut others(s, servers).name)
            .on_submit(move |s: &mut State, _: &mut Tx| add(s, &h, &i, &d));
        let go = ui::button(format!("{key}/off"), "Turn off", Kind::Secondary, Look { disabled: ui.name.text.trim().is_empty(), ..Look::default() });
        let go = go.on_press(move |s: &mut State| add(s, &host, &id, &had));
        let by_name = row().key("by-name").w_full().items_end().gap(8.0).child(form::field("Turn off another by name", None, field).w(260.0)).child(go);
        let seen = self.tools.last_seen().map_or_else(
            || "They're listed once an agent of the project has run.".to_owned(),
            |at| format!("As its agents last had them, {}. Changes apply from each thread's next message.", time_ago(at, self.s.now)),
        );
        let why = ui.saving.error.as_deref().map(|why| ui::error_text(why).key("why"));
        whole.children(filter).children(list).child(faint(seen).key("seen")).child(by_name).children(why)
    }

    fn part(&self, servers: bool) -> El {
        let t = self.tools;
        let (title, adds, about) = if servers {
            (
                "MCP servers",
                "Add server",
                "This project's own MCP servers, on top of the board's. Their tools ask for approval like any other, unless you allow them. Global ones follow the profile's default unless you switch them here.",
            )
        } else {
            (
                "Skills",
                "New skill",
                "This project's own skills, kept on its host rather than in the repository. Global ones (Settings → Skills and MCP) follow the profile's default unless you switch them here. Changes apply from each thread's next message.",
            )
        };
        let of = self.of.clone();
        let look = Look { icon: Some(&icons::PLUS), ..Look::default() };
        let add = ui::button(if servers { "tools/server" } else { "tools/skill" }, adds, Kind::Secondary, look)
            .on_press(move |s: &mut State, tx: &mut Tx| if servers { begin_server(s, &of, None, tx) } else { begin_skill(s, &of, None, tx) });
        let head = row()
            .key("head")
            .w_full()
            .items_center()
            .gap(6.0)
            .child(form::section_title(title))
            .child(help(title, about))
            .child(spacer().key("space"))
            .child(add);
        let own: Vec<El> = if servers { t.mcp_servers.iter().map(|k| self.own(Err(k))).collect() } else { t.skills.iter().map(|k| self.own(Ok(k))).collect() };
        let mine =
            |name: &str| if servers { t.mcp_servers.iter().any(|k| k.enabled && k.name == name) } else { t.skills.iter().any(|k| k.enabled && k.name == name) };
        let shared: Vec<El> = if servers {
            t.global_mcp_servers.iter().map(|k| self.shared(Err(k), mine(&k.name))).collect()
        } else {
            t.global_skills.iter().map(|k| self.shared(Ok(k), mine(&k.name))).collect()
        };
        let key = if servers { "servers" } else { "skills" };
        let own = (!own.is_empty()).then(|| boxed(&format!("own/{key}"), own));
        let shared = (!shared.is_empty()).then(|| {
            let name = text(format!("Global {}", if servers { "MCP servers" } else { "skills" })).font(type_::SMALL).color(theme::muted());
            col().key(format!("global/{key}")).w_full().gap(6.0).child(name).child(boxed(&format!("shared/{key}"), shared))
        });
        col().key(format!("part/{key}")).w_full().gap(12.0).child(head).children(own).children(shared).child(self.others(servers))
    }
}

pub fn view(s: &State, p: &Project) -> Vec<El> {
    match read(s, p) {
        Got::Asking => vec![ui::spinner(14.0, theme::faint())],
        Got::Refused(why) => vec![ui::error_text(&why)],
        Got::Is(tools) => {
            let of = Owner { host: p.host_id.clone(), project: Some(p.id.clone()) };
            let panel = Panel { s, p, of, tools: &tools };
            vec![panel.part(false), ui::line(), panel.part(true)]
        }
    }
}
